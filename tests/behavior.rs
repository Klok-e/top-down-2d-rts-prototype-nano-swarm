#![allow(clippy::duplicate_mod)]

#[path = "behavior/battle_statistics.rs"]
mod battle_statistics;

#[path = "behavior/gameplay_pacing.rs"]
mod gameplay_pacing;

#[path = "behavior/actionable_projection.rs"]
mod actionable_projection;
#[path = "behavior/automatic_claims.rs"]
mod automatic_claims;
#[path = "behavior/automatic_construction_issue34.rs"]
mod automatic_construction_issue34;
#[path = "behavior/blocked_claims.rs"]
mod blocked_claims;
#[path = "behavior/brush_policy.rs"]
mod brush_policy;
#[path = "behavior/build_cost.rs"]
mod build_cost;
#[path = "behavior/build_on_held_ground.rs"]
mod build_on_held_ground;
#[path = "behavior/combat.rs"]
mod combat;
#[path = "behavior/combat_presentation.rs"]
mod combat_presentation;
#[path = "behavior/defender_response.rs"]
mod defender_response;
#[path = "behavior/defender_retreat.rs"]
mod defender_retreat;
#[path = "behavior/defender_staging.rs"]
mod defender_staging;
#[path = "behavior/defender_upkeep.rs"]
mod defender_upkeep;
#[path = "behavior/engaged_movement.rs"]
mod engaged_movement;
#[path = "behavior/filament_planning.rs"]
mod filament_planning;
#[path = "behavior/filaments.rs"]
mod filaments;
#[path = "behavior/fixed_simulation.rs"]
mod fixed_simulation;
#[path = "behavior/full_source_stockpile.rs"]
mod full_source_stockpile;
#[path = "behavior/gather_overlap.rs"]
mod gather_overlap;
#[path = "behavior/gather_owner_filter.rs"]
mod gather_owner_filter;
#[path = "behavior/gather_zone.rs"]
mod gather_zone;
#[path = "behavior/gradual_hauler_pickup.rs"]
mod gradual_hauler_pickup;
#[path = "behavior/growth.rs"]
mod growth;
#[path = "behavior/haul_quota.rs"]
mod haul_quota;
#[path = "behavior/hauler_reachability.rs"]
mod hauler_reachability;
#[path = "behavior/held_ground.rs"]
mod held_ground;
#[path = "behavior/held_ground_buff.rs"]
mod held_ground_buff;
#[path = "behavior/hostiles_acted_on.rs"]
mod hostiles_acted_on;
#[path = "behavior/maintenance.rs"]
mod maintenance;
#[path = "behavior/match_banner.rs"]
mod match_banner;
#[path = "behavior/movement.rs"]
mod movement;
#[path = "behavior/nanobot_death_cleanup.rs"]
mod nanobot_death_cleanup;
#[path = "behavior/nanobot_presentation.rs"]
mod nanobot_presentation;
#[path = "behavior/no_instant_spawning.rs"]
mod no_instant_spawning;
#[path = "behavior/opponent_swarm.rs"]
mod opponent_swarm;
#[path = "behavior/outside_opponent.rs"]
mod outside_opponent;
#[path = "behavior/per_swarm_claim_ownership.rs"]
mod per_swarm_claim_ownership;
#[path = "behavior/physical_worker_gather.rs"]
mod physical_worker_gather;
#[path = "behavior/planned_structure.rs"]
mod planned_structure;
#[path = "behavior/population_demand.rs"]
mod population_demand;
#[path = "behavior/production_facility.rs"]
mod production_facility;
#[path = "behavior/production_facility_planned.rs"]
mod production_facility_planned;
#[path = "behavior/regional_allocation.rs"]
mod regional_allocation;
#[path = "behavior/replay.rs"]
mod replay;
#[path = "behavior/scripted_opponent.rs"]
mod scripted_opponent;
#[path = "behavior/sink_placement.rs"]
mod sink_placement;
#[path = "behavior/sink_stockpile.rs"]
mod sink_stockpile;
#[path = "behavior/skirmish.rs"]
mod skirmish;
#[path = "behavior/source_stockpile_flow.rs"]
mod source_stockpile_flow;
#[path = "behavior/source_stockpile_placement.rs"]
mod source_stockpile_placement;
#[path = "behavior/status_panel.rs"]
mod status_panel;
#[path = "behavior/stockpile_and_haul.rs"]
mod stockpile_and_haul;
#[path = "behavior/structure_overlay.rs"]
mod structure_overlay;
#[path = "behavior/tactical_overlay.rs"]
mod tactical_overlay;
#[path = "behavior/terminal_logistics_priority.rs"]
mod terminal_logistics_priority;
#[path = "behavior/territory_projection.rs"]
mod territory_projection;
#[path = "behavior/upkeep_before_growth.rs"]
mod upkeep_before_growth;
#[path = "behavior/world_space_nanobots.rs"]
mod world_space_nanobots;
#[path = "behavior/zone_brush_ui_capture.rs"]
mod zone_brush_ui_capture;

#[path = "behavior/exterior_haul.rs"]
mod exterior_haul;
#[path = "behavior/exterior_movement.rs"]
mod exterior_movement;
#[path = "behavior/exterior_work.rs"]
mod exterior_work;
#[path = "behavior/local_avoidance.rs"]
mod local_avoidance;
#[path = "behavior/production_exits.rs"]
mod production_exits;

#[path = "behavior/construction_access.rs"]
mod construction_access;
#[path = "behavior/structure_clearing.rs"]
mod structure_clearing;

#[path = "behavior/navigation_budget.rs"]
mod navigation_budget;

#[path = "behavior/physical_world.rs"]
mod physical_world;

#[path = "behavior/task_reachability.rs"]
mod task_reachability;
#[path = "behavior/worker_route_recovery.rs"]
mod worker_route_recovery;

#[path = "behavior/independent_claims.rs"]
mod independent_claims;

#[path = "behavior/congestion.rs"]
mod congestion;

#[path = "behavior/direct_traffic.rs"]
mod direct_traffic;
#[path = "behavior/work_navigation.rs"]
mod work_navigation;

#[path = "behavior/rock_terrain.rs"]
mod rock_terrain;

#[path = "behavior/deposit_presentation.rs"]
mod deposit_presentation;

#[path = "behavior/same_match.rs"]
mod same_match;
#[path = "behavior/scenario_selection.rs"]
mod scenario_selection;

#[path = "behavior/swarm_elimination.rs"]
mod swarm_elimination;

#[path = "behavior/agent_match_snapshot.rs"]
mod agent_match_snapshot;

#[path = "behavior/agent_tuning.rs"]
mod agent_tuning;
#[path = "behavior/autonomy_tuning.rs"]
mod autonomy_tuning;
#[path = "behavior/combat_tuning.rs"]
mod combat_tuning;
#[path = "behavior/economy_tuning.rs"]
mod economy_tuning;
#[path = "behavior/live_logistics_tuning.rs"]
mod live_logistics_tuning;
#[path = "behavior/presentation_tuning.rs"]
mod presentation_tuning;
#[path = "behavior/tuning_transaction.rs"]
mod tuning_transaction;

#[path = "behavior/hitch_recorder.rs"]
mod hitch_recorder;

#[path = "behavior/army_orders.rs"]
mod army_orders;
#[path = "behavior/attacks.rs"]
mod attacks;
#[path = "behavior/claims_on_hostile_ground.rs"]
mod claims_on_hostile_ground;
#[path = "behavior/defender_target.rs"]
mod defender_target;
#[path = "behavior/garrisons.rs"]
mod garrisons;
#[path = "behavior/schedule_order.rs"]
mod schedule_order;
#[path = "behavior/stronghold_buttons.rs"]
mod stronghold_buttons;
#[path = "behavior/strongholds.rs"]
mod strongholds;
#[path = "behavior/watch_speed.rs"]
mod watch_speed;
