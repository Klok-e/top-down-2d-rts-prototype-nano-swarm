//! A stable checksum of the simulation, computed on demand.
//!
//! The checksum exists so that two runs of one match can be compared tick by
//! tick: it answers "did the simulation reach the same state?" and, through its
//! categories, "where did it first differ?". It is never computed by the game
//! itself.
//!
//! Rules every value follows:
//!
//! * No `Entity` value is hashed and no entity order is used. Entities are
//!   visited in the order of their simulation identity ([`SimId`], a
//!   counter assigned when the simulation spawns them), or by position where
//!   an entity kind has none, and an entity a record refers to is replaced by
//!   the identity or position of the thing it refers to.
//! * Floats are hashed by their bits.
//! * The checksum does not sort away a difference: two runs that give two
//!   Nanobots each other's identity differ.
//!
//! Not covered: presentation and statistics, the progress and caches of route
//! searches, the routes and approaches Nanobots follow, a trained policy's
//! encoder and sampling, the reviews of garrisons, staging and ways to blocked
//! claims, and the private scratch state of individual systems. A difference in
//! those that matters shows soon after in a covered category.

use bevy::{ecs::entity::EntityHashMap, prelude::*};

use crate::{
    claim::ClaimGrid,
    nanobot::{
        AdmittedToWork, AllocationClock, Attacks, Cargo, ClearingEvacuation, Commitment,
        DefenderAttackCooldown, DefenderResponse, DefenderRout, DefenderTargets, DefenderUpkeep,
        DirectMovementComponent, Disbanded, ExpansionHistory, ExtractProgress, FacilityClaimTimes,
        Filament, GarrisonPost, GatherAssignment, GatherQuotas, GrowingCells, HaulQuotas,
        HaulerAssignment, HaulerLoading, Health, HeldGround, HeldGroundBuff, LogisticsReservation,
        MaintenanceAssignment, MaintenanceProgress, MatchOutcome, MaterialWorkProgress, Nanobot,
        NanobotType, OpportunityTarget, OwnerSwarm, PlannedStructure, PlannedStructureClaim,
        PlannedStructureProgress, PopulationDemand, ProductionFacility, ProductionPressure,
        RegionalLease, RegionalServiceAges, RemainingTravel, RestartCycles, ReturningCargo,
        ReturningToStockpile, SimId, SimIds, SkirmishMember, SkirmishParties, SpareGathering,
        StrategicController, StrongholdMember, Strongholds, Structure, SwarmId, SwarmMember,
        TerminalDemandAges, TrafficYield, VelocityComponent, WaitingForWork, WaveMember,
        WorkApproach, WorkBlocked,
    },
    navigation::Navigation,
    resources::{ResourceDeposit, ResourceKind, ResourceLedger, Stockpile, StockpileRole},
};

/// The checksum of one fixed tick: the whole and each category.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SimChecksum {
    /// Completed fixed ticks of the match's clock.
    pub tick: u64,
    /// Every category's value, in order, folded into one.
    pub total: u64,
    pub categories: Vec<CategoryChecksum>,
}

/// One category's value and how many records went into it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CategoryChecksum {
    pub name: &'static str,
    pub value: u64,
    pub records: u64,
}

impl SimChecksum {
    /// The first category in which `self` and `other` differ.
    pub fn first_difference(
        &self,
        other: &Self,
    ) -> Option<(&'static str, CategoryChecksum, CategoryChecksum)> {
        self.categories
            .iter()
            .zip(&other.categories)
            .find(|(left, right)| left != right)
            .map(|(left, right)| (left.name, *left, *right))
    }

    pub fn to_json(&self) -> serde_json::Value {
        let categories = self
            .categories
            .iter()
            .map(|category| {
                (
                    category.name.to_string(),
                    serde_json::json!({
                        "value": format!("{:016x}", category.value),
                        "records": category.records,
                    }),
                )
            })
            .collect::<serde_json::Map<_, _>>();
        serde_json::json!({
            "tick": self.tick,
            "total": format!("{:016x}", self.total),
            "categories": categories,
        })
    }
}

/// A running 64-bit digest. Order matters; floats go in as their bits.
#[derive(Clone, Copy)]
struct Digest(u64);

impl Digest {
    fn new() -> Self {
        Self(0x9E37_79B9_7F4A_7C15)
    }

    fn mix(value: u64) -> u64 {
        let mut z = value.wrapping_add(0x9E37_79B9_7F4A_7C15);
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn u64(&mut self, value: u64) -> &mut Self {
        self.0 = Self::mix(self.0 ^ value).wrapping_add(self.0.rotate_left(23));
        self
    }

    fn u32(&mut self, value: u32) -> &mut Self {
        self.u64(u64::from(value))
    }

    fn i32(&mut self, value: i32) -> &mut Self {
        self.u64(value as u32 as u64)
    }

    fn bool(&mut self, value: bool) -> &mut Self {
        self.u64(u64::from(value))
    }

    fn f32(&mut self, value: f32) -> &mut Self {
        self.u32(value.to_bits())
    }

    fn vec2(&mut self, value: Vec2) -> &mut Self {
        self.f32(value.x).f32(value.y)
    }

    fn ivec2(&mut self, value: IVec2) -> &mut Self {
        self.i32(value.x).i32(value.y)
    }

    /// Everything `value` prints. Its text must name no `Entity` and come from no hash
    /// container.
    fn debug(&mut self, value: impl std::fmt::Debug) -> &mut Self {
        use std::fmt::Write;
        write!(self, "{value:?}").expect("a digest takes any text");
        self
    }

    fn option<T>(&mut self, value: Option<T>, mut put: impl FnMut(&mut Self, T)) -> &mut Self {
        match value {
            Some(value) => {
                self.u64(1);
                put(self, value);
            }
            None => {
                self.u64(0);
            }
        }
        self
    }
}

impl std::fmt::Write for Digest {
    fn write_str(&mut self, text: &str) -> std::fmt::Result {
        for byte in text.bytes() {
            self.u64(u64::from(byte));
        }
        Ok(())
    }
}

/// What each entity a record may refer to is called in the checksum.
struct Keys(EntityHashMap<u64>);

impl Keys {
    fn collect(world: &mut World) -> Self {
        let mut keys = EntityHashMap::default();
        let mut identified = world.query::<(Entity, &SimId, Option<&Transform>)>();
        for (entity, identity, transform) in identified.iter(world) {
            let mut digest = Digest::new();
            digest.u64(identity.value());
            digest.option(transform, |digest, transform| {
                digest.vec2(transform.translation.truncate());
            });
            keys.insert(entity, digest.0);
        }
        let mut deposits = world.query::<(Entity, &ResourceDeposit, &Transform)>();
        for (entity, deposit, transform) in deposits.iter(world) {
            let mut digest = Digest::new();
            digest.u64(2);
            digest
                .vec2(transform.translation.truncate())
                .f32(deposit.radius);
            keys.insert(entity, digest.0);
        }
        let mut swarms = world.query::<(Entity, &SwarmId, &crate::nanobot::Swarm)>();
        for (entity, id, _) in swarms.iter(world) {
            keys.insert(entity, Digest::new().u64(3).u32(id.0).0);
        }
        Self(keys)
    }

    fn of(&self, entity: Entity) -> u64 {
        self.0.get(&entity).copied().unwrap_or(u64::MAX)
    }
}

/// Records of one category: each carries the key it is ordered by.
struct Category {
    name: &'static str,
    records: Vec<(u64, u64)>,
}

impl Category {
    fn new(name: &'static str) -> Self {
        Self {
            name,
            records: Vec::new(),
        }
    }

    fn push(&mut self, order: u64, record: Digest) {
        self.records.push((order, record.0));
    }

    fn finish(mut self) -> CategoryChecksum {
        self.records.sort_unstable();
        let mut digest = Digest::new();
        digest.u64(self.records.len() as u64);
        for (order, record) in &self.records {
            digest.u64(*order).u64(*record);
        }
        CategoryChecksum {
            name: self.name,
            value: digest.0,
            records: self.records.len() as u64,
        }
    }
}

fn position_order(position: Vec2) -> u64 {
    Digest::new().vec2(position).0
}

/// The checksum of the simulation as the world stands now.
pub fn sim_checksum(world: &mut World) -> SimChecksum {
    let tick = world.get_resource::<Time<Fixed>>().map_or(0, |time| {
        (time.elapsed_secs_f64() * crate::SIMULATION_HZ).round() as u64
    });
    let keys = Keys::collect(world);
    let categories = vec![
        nanobots(world).finish(),
        structures(world, &keys).finish(),
        planned_structures(world, &keys).finish(),
        filaments(world, &keys).finish(),
        held_ground(world).finish(),
        claims(world).finish(),
        stockpiles(world, &keys).finish(),
        deposits(world).finish(),
        army(world).finish(),
        defender_targets(world).finish(),
        upkeep(world, &keys).finish(),
        outcome(world).finish(),
        planning(world, &keys).finish(),
        navigation(world).finish(),
    ];
    let mut total = Digest::new();
    total.u64(tick);
    for category in &categories {
        total.u64(category.value);
    }
    SimChecksum {
        tick,
        total: total.0,
        categories,
    }
}

/// What the swarms' periodic decisions remember between ticks: clocks, windows, quotas,
/// waiting ages and controllers.
fn planning(world: &mut World, keys: &Keys) -> Category {
    let swarms = swarm_ids(world);
    let mut category = Category::new("planning");
    let mut whole = Digest::new();
    whole
        .debug(world.get_resource::<AllocationClock>())
        .debug(world.get_resource::<HaulQuotas>())
        .debug(world.get_resource::<RegionalServiceAges>())
        .debug(
            world
                .get_resource::<GatherQuotas>()
                .map(GatherQuotas::clocks),
        )
        .debug(world.get_resource::<SimIds>().map(SimIds::handed_out));
    category.push(0, whole);

    for &swarm in &swarms {
        let mut d = Digest::new();
        d.u64(1).u32(swarm.0);
        if let Some(demand) = world.get_resource::<PopulationDemand>() {
            d.debug(NanobotType::ALL.map(|kind| demand.desired_for(swarm, kind)));
        }
        if let Some(pressure) = world.get_resource::<ProductionPressure>() {
            d.u32(pressure.ticks_for(swarm));
        }
        if let Some(growing) = world.get_resource::<GrowingCells>() {
            d.debug(growing.get(swarm));
        }
        category.push(Digest::new().u64(1).u32(swarm.0).0, d);
    }
    if let Some(quotas) = world.get_resource::<GatherQuotas>() {
        for (swarm, deposit, tick, ring) in quotas.turn_aways() {
            let mut d = Digest::new();
            d.u64(2)
                .u32(swarm.0)
                .u64(keys.of(deposit))
                .u64(tick)
                .debug(ring);
            let order = Digest::new().u64(2).u32(swarm.0).u64(keys.of(deposit)).0;
            category.push(order, d);
        }
    }
    let mut terminals = world.query_filtered::<(Entity, &SimId), Or<(
        With<ProductionFacility>,
        With<PlannedStructure>,
        With<Stockpile>,
    )>>();
    let (ages, supply) = (
        world.get_resource::<TerminalDemandAges>(),
        world.get_resource::<ExpansionHistory>(),
    );
    for (entity, identity) in terminals.iter(world) {
        let mut d = Digest::new();
        d.u64(3)
            .u64(identity.value())
            .debug(ages.map(|ages| ages.waiting_ticks(entity)));
        for &swarm in &swarms {
            d.f32(supply.map_or(0.0, |supply| supply.drop_rate(swarm, entity)));
        }
        category.push(Digest::new().u64(3).u64(identity.value()).0, d);
    }
    let mut controllers = world.query::<&StrategicController>();
    for controller in controllers.iter(world) {
        let mut d = Digest::new();
        d.u64(4)
            .u32(controller.owner().0)
            .debug(controller.clocks());
        category.push(Digest::new().u64(4).u32(controller.owner().0).0, d);
    }
    category
}

fn put_swarm_entity(digest: &mut Digest, keys: &Keys, entity: Entity) {
    digest.u64(keys.of(entity));
}

/// Each Nanobot's identity with the digest of each group of its fields, in identity order.
/// Tells which field of a Nanobot differs between two runs.
pub fn nanobot_fields(world: &mut World) -> Vec<(u64, Vec<(&'static str, u64)>)> {
    let keys = Keys::collect(world);
    let mut query = world.query_filtered::<Entity, With<Nanobot>>();
    let entities = query.iter(world).collect::<Vec<_>>();
    let mut bots = Vec::with_capacity(entities.len());
    for entity in entities {
        let bot = world.entity(entity);
        let identity = bot.get::<SimId>().map_or(u64::MAX, SimId::value);
        let mut fields = Vec::<(&'static str, u64)>::with_capacity(20);
        let mut group = |name: &'static str, put: &mut dyn FnMut(&mut Digest)| {
            let mut d = Digest::new();
            put(&mut d);
            fields.push((name, d.0));
        };
        group("kind", &mut |d| {
            d.option(bot.get::<NanobotType>(), |d, kind| {
                d.u32(*kind as u32);
            });
            d.option(bot.get::<SwarmMember>(), |d, member| {
                d.u32(member.0.0);
            });
        });
        group("position", &mut |d| {
            d.option(bot.get::<Transform>(), |d, transform| {
                d.vec2(transform.translation.truncate());
            });
        });
        group("velocity", &mut |d| {
            d.option(bot.get::<VelocityComponent>(), |d, velocity| {
                d.vec2(velocity.value);
            });
        });
        group("health", &mut |d| {
            d.option(bot.get::<Health>(), |d, health| {
                d.u32(health.current).u32(health.max);
            });
        });
        group("commitment", &mut |d| {
            d.option(bot.get::<Commitment>(), |d, commitment| {
                d.u32(*commitment as u32);
            });
        });
        group("cargo", &mut |d| {
            d.option(bot.get::<Cargo>(), |d, cargo| {
                d.u32(cargo.kind as u32).u32(cargo.amount);
            });
        });
        group("movement", &mut |d| {
            d.option(bot.get::<DirectMovementComponent>(), |d, movement| {
                d.vec2(movement.xy)
                    .f32(movement.stop_radius)
                    .option(movement.speed, |d, speed| {
                        d.f32(speed);
                    });
            });
            d.option(bot.get::<RemainingTravel>(), |d, travel| {
                d.f32(travel.0);
            });
        });
        group("gather", &mut |d| {
            d.option(bot.get::<GatherAssignment>(), |d, assignment| {
                d.ivec2(assignment.cell).u64(keys.of(assignment.deposit));
            });
            d.option(bot.get::<ExtractProgress>(), |d, progress| {
                d.u32(progress.collected);
            });
            d.option(bot.get::<MaterialWorkProgress>(), |d, progress| {
                d.u32(progress.ticks_elapsed);
            });
            d.option(bot.get::<ReturningToStockpile>(), |d, returning| {
                d.u64(keys.of(returning.stockpile));
            });
        });
        group("haul", &mut |d| {
            d.option(bot.get::<HaulerAssignment>(), |d, assignment| {
                d.u64(keys.of(assignment.source))
                    .u64(keys.of(assignment.sink))
                    .u32(assignment.pickup_role as u32);
            });
            d.option(bot.get::<LogisticsReservation>(), |d, reservation| {
                d.u64(keys.of(reservation.source))
                    .u64(keys.of(reservation.destination))
                    .u32(reservation.amount)
                    .u32(reservation.source_remaining)
                    .u32(reservation.destination_remaining);
            });
            let claim = world
                .get_resource::<FacilityClaimTimes>()
                .and_then(|times| times.claim_of(entity));
            d.debug(claim);
        });
        group("work", &mut |d| {
            d.option(bot.get::<MaintenanceAssignment>(), |d, assignment| {
                d.ivec2(assignment.cell).u64(keys.of(assignment.target));
            });
            d.option(bot.get::<MaintenanceProgress>(), |d, progress| {
                d.ivec2(progress.cell)
                    .u64(keys.of(progress.target))
                    .u32(progress.ticks_worked);
            });
            d.option(bot.get::<PlannedStructureClaim>(), |d, claim| {
                d.ivec2(claim.cell).u64(keys.of(claim.target));
            });
            d.option(bot.get::<PlannedStructureProgress>(), |d, progress| {
                d.ivec2(progress.cell).u64(keys.of(progress.target));
            });
        });
        group("defense", &mut |d| {
            d.option(bot.get::<DefenderResponse>(), |d, response| {
                d.u64(keys.of(response.target));
            });
            d.option(bot.get::<DefenderRout>(), |d, rout| {
                d.ivec2(rout.cell).u64(rout.started_tick);
            });
            d.option(bot.get::<DefenderAttackCooldown>(), |d, cooldown| {
                d.debug(cooldown);
            });
        });
        group("army", &mut |d| {
            d.option(bot.get::<StrongholdMember>(), |d, member| {
                d.ivec2(member.cell);
            });
            d.option(bot.get::<WaveMember>(), |d, member| {
                d.ivec2(member.stronghold)
                    .option(member.returning_to, |d, cell| {
                        d.ivec2(cell);
                    });
            });
            d.option(bot.get::<SkirmishMember>(), |d, member| {
                d.ivec2(member.front).ivec2(member.target);
            });
            d.option(bot.get::<GarrisonPost>(), |d, post| {
                d.ivec2(post.cell);
            });
        });
        group("lease", &mut |d| {
            d.option(bot.get::<RegionalLease>(), |d, lease| {
                d.i32(lease.region.x)
                    .i32(lease.region.y)
                    .u32(lease.category as u32)
                    .option(lease.owner, |d, owner| {
                        d.u32(owner.0);
                    })
                    .u64(lease.expires_at_tick())
                    .u64(lease.progress_checkpoint());
                match lease.target {
                    OpportunityTarget::Gather { deposit, cell } => {
                        d.u64(1).u64(keys.of(deposit)).ivec2(cell);
                    }
                    OpportunityTarget::PlannedBuild { structure, kind } => {
                        d.u64(2).u64(keys.of(structure)).u32(kind as u32);
                    }
                    OpportunityTarget::Maintenance { structure } => {
                        d.u64(3).u64(keys.of(structure));
                    }
                    OpportunityTarget::Haul { source, sink, kind } => {
                        d.u64(4)
                            .u64(keys.of(source))
                            .u64(keys.of(sink))
                            .u32(kind as u32);
                    }
                }
            });
        });
        group("markers", &mut |d| {
            for flag in [
                bot.contains::<HeldGroundBuff>(),
                bot.contains::<SpareGathering>(),
                bot.contains::<HaulerLoading>(),
                bot.contains::<ReturningCargo>(),
                bot.contains::<Disbanded>(),
                bot.contains::<WaitingForWork>(),
                bot.contains::<AdmittedToWork>(),
                bot.contains::<WorkBlocked>(),
                bot.contains::<WorkApproach>(),
                bot.contains::<ClearingEvacuation>(),
                bot.contains::<RegionalLease>(),
                bot.contains::<TrafficYield>(),
            ] {
                d.bool(flag);
            }
        });
        bots.push((identity, fields));
    }
    bots.sort_unstable_by_key(|(identity, _)| *identity);
    bots
}

fn nanobots(world: &mut World) -> Category {
    let mut category = Category::new("nanobots");
    for (identity, fields) in nanobot_fields(world) {
        let mut d = Digest::new();
        d.u64(identity);
        for (_, value) in fields {
            d.u64(value);
        }
        category.push(identity, d);
    }
    category
}

fn structures(world: &mut World, keys: &Keys) -> Category {
    let mut category = Category::new("structures");
    let mut query = world.query_filtered::<(
        &SimId,
        &Structure,
        Option<&Transform>,
        Option<&OwnerSwarm>,
        Option<&ProductionFacility>,
        Option<&RestartCycles>,
    ), Without<Filament>>();
    for (identity, structure, transform, owner, facility, restart) in query.iter(world) {
        let mut d = Digest::new();
        d.u64(identity.value())
            .u32(structure.kind as u32)
            .u32(structure.health)
            .u32(structure.ticks_since_maintained)
            .bool(structure.suspended)
            .bool(structure.withering);
        d.option(transform, |d, transform| {
            d.vec2(transform.translation.truncate());
        });
        d.option(owner, |d, owner| {
            put_swarm_entity(d, keys, owner.0);
        });
        d.option(facility, |d, facility| {
            d.u32(facility.progress)
                .option(facility.finished_at, |d, tick| {
                    d.u64(tick);
                })
                .option(facility.current_target, |d, kind| {
                    d.u32(kind as u32);
                })
                .option(facility.next_target, |d, kind| {
                    d.u32(kind as u32);
                })
                .u32(facility.queued_space)
                .option(facility.measured_lead_ticks, |d, ticks| {
                    d.f32(ticks);
                });
        });
        d.debug(restart);
        category.push(identity.value(), d);
    }
    category
}

fn planned_structures(world: &mut World, keys: &Keys) -> Category {
    let mut category = Category::new("planned_structures");
    let mut query = world.query::<(
        &SimId,
        &PlannedStructure,
        Option<&Transform>,
        Option<&OwnerSwarm>,
    )>();
    for (identity, plan, transform, owner) in query.iter(world) {
        let (done, total) = plan.construction_progress();
        let mut d = Digest::new();
        d.u64(identity.value())
            .u32(plan.kind as u32)
            .ivec2(plan.cell)
            .u32(done)
            .u32(total)
            .u32(plan.mineral_cost())
            .u32(plan.minerals())
            .bool(plan.is_rejoin())
            .u64(plan.active_worker().map_or(0, |worker| keys.of(worker)));
        d.option(transform, |d, transform| {
            d.vec2(transform.translation.truncate());
        });
        d.option(owner, |d, owner| {
            put_swarm_entity(d, keys, owner.0);
        });
        category.push(identity.value(), d);
    }
    category
}

fn filaments(world: &mut World, keys: &Keys) -> Category {
    let mut category = Category::new("filaments");
    let mut query = world.query_filtered::<(
        Entity,
        &SimId,
        &Structure,
        Option<&Transform>,
        Option<&OwnerSwarm>,
    ), With<Filament>>();
    let ground = world.get_resource::<HeldGround>();
    for (entity, identity, structure, transform, owner) in query.iter(world) {
        let mut d = Digest::new();
        d.u32(ground.map_or(0, |ground| ground.withered_ticks(entity)));
        d.u64(identity.value())
            .u32(structure.health)
            .u32(structure.ticks_since_maintained)
            .bool(structure.suspended)
            .bool(structure.withering);
        d.option(transform, |d, transform| {
            d.vec2(transform.translation.truncate());
        });
        d.option(owner, |d, owner| {
            put_swarm_entity(d, keys, owner.0);
        });
        category.push(identity.value(), d);
    }
    category
}

fn held_ground(world: &World) -> Category {
    let mut category = Category::new("held_ground");
    if let Some(ground) = world.get_resource::<HeldGround>() {
        for (cell, held) in ground.cells() {
            let mut d = Digest::new();
            d.ivec2(cell).u32(held.holder.0).bool(held.cut_off);
            category.push(Digest::new().ivec2(cell).0, d);
        }
    }
    category
}

fn claims(world: &World) -> Category {
    let mut category = Category::new("claims");
    let Some(grid) = world.get_resource::<ClaimGrid>() else {
        return category;
    };
    for (cell, state) in grid.iter_active_cells() {
        for owner in state.owners() {
            let mut d = Digest::new();
            d.ivec2(cell)
                .u32(owner.0)
                .option(grid.claim_order(owner, cell), |d, order| {
                    d.u64(order);
                });
            category.push(Digest::new().ivec2(cell).u32(owner.0).0, d);
        }
    }
    for (swarm, cell) in grid.refusals() {
        let mut d = Digest::new();
        d.u64(1).ivec2(cell).u32(swarm.0);
        category.push(Digest::new().u64(1).ivec2(cell).u32(swarm.0).0, d);
    }
    category
}

fn stockpiles(world: &mut World, keys: &Keys) -> Category {
    let mut category = Category::new("stockpiles");
    let mut query = world.query::<(
        &SimId,
        Option<&Stockpile>,
        Option<&StockpileRole>,
        Option<&ProductionFacility>,
        Option<&PlannedStructure>,
    )>();
    for (identity, stockpile, role, facility, plan) in query.iter(world) {
        if stockpile.is_none() && facility.is_none() && plan.is_none() {
            continue;
        }
        let mut d = Digest::new();
        d.u64(identity.value());
        d.option(stockpile, |d, stockpile| {
            d.u32(stockpile.kind as u32)
                .u32(stockpile.amount)
                .u32(stockpile.capacity);
        });
        d.option(role, |d, role| {
            d.u32(matches!(role, StockpileRole::Sink) as u32);
        });
        d.option(facility, |d, facility| {
            d.u32(facility.input_kind as u32)
                .u32(facility.input_amount)
                .u32(facility.input_capacity);
        });
        d.option(plan, |d, plan| {
            d.u32(plan.minerals());
        });
        category.push(identity.value(), d);
    }
    let _ = keys;
    category
}

fn deposits(world: &mut World) -> Category {
    let mut category = Category::new("deposits");
    let mut query = world.query::<(&ResourceDeposit, &Transform)>();
    for (deposit, transform) in query.iter(world) {
        let position = transform.translation.truncate();
        let mut d = Digest::new();
        d.vec2(position)
            .u32(deposit.kind as u32)
            .u32(deposit.amount)
            .u32(deposit.capacity)
            .f32(deposit.radius);
        category.push(position_order(position), d);
    }
    category
}

fn swarm_ids(world: &mut World) -> Vec<SwarmId> {
    let mut query = world.query_filtered::<&SwarmId, With<crate::nanobot::Swarm>>();
    let mut ids = query.iter(world).copied().collect::<Vec<_>>();
    ids.sort_unstable();
    ids
}

fn army(world: &mut World) -> Category {
    let swarms = swarm_ids(world);
    let mut category = Category::new("army");
    if let Some(strongholds) = world.get_resource::<Strongholds>() {
        for (swarm, cell, stronghold) in strongholds.iter() {
            let mut d = Digest::new();
            d.u64(1)
                .u32(swarm.0)
                .ivec2(cell)
                .u32(stronghold.share)
                .u32(stronghold.called)
                .u32(stronghold.standing);
            category.push(Digest::new().u64(1).u32(swarm.0).ivec2(cell).0, d);
        }
    }
    if let Some(attacks) = world.get_resource::<Attacks>() {
        for (swarm, from, attack) in attacks.iter() {
            let mut d = Digest::new();
            d.u64(2)
                .u32(swarm.0)
                .ivec2(from)
                .ivec2(attack.target)
                .u32(attack.set_out)
                .u32(attack.alive);
            category.push(Digest::new().u64(2).u32(swarm.0).ivec2(from).0, d);
        }
        for &swarm in &swarms {
            let counts = attacks.counts(swarm);
            let mut d = Digest::new();
            d.u64(3)
                .u32(swarm.0)
                .u32(counts.ordered)
                .u32(counts.cancelled)
                .u32(counts.won)
                .u32(counts.lost);
            category.push(Digest::new().u64(3).u32(swarm.0).0, d);
        }
    }
    if let Some(parties) = world.get_resource::<SkirmishParties>() {
        for &swarm in &swarms {
            for (front, target) in parties.of(swarm) {
                let mut d = Digest::new();
                d.u64(4).u32(swarm.0).ivec2(front).ivec2(target);
                category.push(Digest::new().u64(4).u32(swarm.0).ivec2(front).0, d);
            }
        }
    }
    category
}

fn defender_targets(world: &mut World) -> Category {
    let swarms = swarm_ids(world);
    let mut category = Category::new("defender_targets");
    if let Some(targets) = world.get_resource::<DefenderTargets>() {
        for swarm in swarms {
            let mut d = Digest::new();
            d.u32(swarm.0)
                .option(targets.get(swarm), |d, target| {
                    d.u32(target);
                })
                .bool(targets.is_driven(swarm));
            category.push(u64::from(swarm.0), d);
        }
    }
    category
}

fn upkeep(world: &mut World, keys: &Keys) -> Category {
    let swarms = swarm_ids(world);
    let mut category = Category::new("upkeep");
    let Some(upkeep) = world.get_resource::<DefenderUpkeep>() else {
        return category;
    };
    for &swarm in &swarms {
        let account = upkeep.account(swarm);
        let mut d = Digest::new();
        d.u32(swarm.0)
            .u32(account.debt)
            .u64(account.paid)
            .u64(account.disbanded);
        d.f32(account.carry()).u32(account.hold());
        category.push(u64::from(swarm.0), d);
    }
    for (stockpile, held) in upkeep.reserves() {
        let mut d = Digest::new();
        d.u64(u64::MAX).u64(keys.of(stockpile)).u32(held);
        category.push(Digest::new().u64(keys.of(stockpile)).0, d);
    }
    if let Some(ledger) = world.get_resource::<ResourceLedger>() {
        for &swarm in &swarms {
            let mut d = Digest::new();
            d.u64(u64::MAX - 1)
                .u32(swarm.0)
                .u32(ledger.total_for(swarm, ResourceKind::Minerals))
                .u64(ledger.extracted_minerals_for(swarm))
                .u64(ledger.consumed_minerals_for(swarm))
                .u64(ledger.mineral_starved_facility_ticks_for(swarm));
            category.push(Digest::new().u64(u64::MAX - 1).u32(swarm.0).0, d);
        }
    }
    category
}

/// What the navigation scheduler did in the latest tick: which requests it served and how
/// much work it spent, so a difference in the order of route requests shows at once.
fn navigation(world: &World) -> Category {
    let mut category = Category::new("navigation");
    if let Some(navigation) = world.get_resource::<Navigation>() {
        let work = navigation.work();
        let mut d = Digest::new();
        d.u64(navigation.revision())
            .u64(work.tick)
            .u64(work.work as u64)
            .u64(work.pending as u64)
            .u64(work.completed as u64)
            .u64(work.movement_work as u64)
            .u64(work.background_work as u64)
            .u64(work.movement_pending as u64)
            .u64(work.owned_movement_pending as u64)
            .u64(work.connectivity_pending as u64)
            .u64(work.construction_pending as u64)
            .u64(work.oldest_movement_ticks)
            .u64(work.oldest_background_ticks)
            .u64(work.max_latency_ticks)
            .u64(work.hierarchy_cells as u64)
            .u64(work.hierarchy_chunks as u64)
            .u64(work.coarse_expansions as u64)
            .u64(work.fine_expansions as u64);
        category.push(0, d);
        for request in navigation.request_fingerprint() {
            let mut d = Digest::new();
            for value in request {
                d.u64(value);
            }
            category.push(request[0] + 1, d);
        }
    }
    category
}

fn outcome(world: &World) -> Category {
    let mut category = Category::new("outcome");
    if let Some(outcome) = world.get_resource::<MatchOutcome>() {
        let mut d = Digest::new();
        match outcome {
            MatchOutcome::InProgress => d.u64(0),
            MatchOutcome::Winner(swarm) => d.u64(1).u32(swarm.0),
            MatchOutcome::Draw => d.u64(2),
        };
        category.push(0, d);
    }
    category
}
