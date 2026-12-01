use bevy::prelude::Resource;
use serde::{Deserialize, Deserializer, Serialize, de::IgnoredAny};

use super::TuningField;

const MAX_CHARGE_AMOUNT: f64 = 3_600.0;

macro_rules! tuning_schema {
    ($( $section:ident: $section_type:ident { $( $field:ident: $ty:ty = $default:expr => ($label:literal, $unit:literal, $scale:expr, $step:expr, $min:expr, $max:expr); )* } $(=> ignore [$($retired:ident),+])? )*) => {
        #[derive(Resource, Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
        #[serde(deny_unknown_fields)]
        pub struct Tuning { $(pub $section: $section_type,)* }
        $(
            tuning_schema!(@section $section_type { $($field: $ty,)* } $(ignore [$($retired),+])?);
            impl Default for $section_type {
                fn default() -> Self { Self { $($field: $default,)* } }
            }
        )*
        impl Tuning {
            pub fn fields() -> &'static [TuningField] {
                &[$($(TuningField {
                    key: concat!(stringify!($section), ".", stringify!($field)),
                    group: stringify!($section), label: $label, unit: $unit,
                    scale: $scale, step: $step,
                    min: ($min) * ($scale), max: ($max) * ($scale),
                },)*)*]
            }
            pub fn get(&self, key: &str) -> Option<f64> {
                match key {
                    $($(concat!(stringify!($section), ".", stringify!($field)) => Some(self.$section.$field as f64 * ($scale)),)*)*
                    _ => None,
                }
            }
            pub fn with_value(&self, key: &str, display_value: f64) -> Result<Self, String> {
                if !display_value.is_finite() { return Err("Value must be finite".into()); }
                let mut next = self.clone();
                match key {
                    $($(concat!(stringify!($section), ".", stringify!($field)) => {
                        let native = display_value / ($scale);
                        if native < ($min) || native > ($max) {
                            return Err(format!("{} must be between {} and {} {}", $label, ($min) * ($scale), ($max) * ($scale), $unit));
                        }
                        let converted = native as $ty;
                        if stringify!($ty).starts_with('u') && (native - native.round()).abs() > 0.000001 {
                            return Err(format!("{} must use whole native units", $label));
                        }
                        next.$section.$field = if stringify!($ty).starts_with('u') { native.round() as $ty } else { converted };
                    },)*)*
                    _ => return Err(format!("Unknown tuning key: {key}")),
                }
                next.validate()?;
                Ok(next)
            }
            pub fn validate(&self) -> Result<(), String> {
                $($(let value = self.$section.$field as f64;
                if !value.is_finite() || value < ($min) || value > ($max) {
                    return Err(format!("Invalid {}.{}", stringify!($section), stringify!($field)));
                })*)*
                self.validate_relationships()
            }
        }
    };
    (@section $section_type:ident { $($field:ident: $ty:ty,)* }) => {
        #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
        #[serde(deny_unknown_fields)]
        pub struct $section_type { $(pub $field: $ty,)* }
    };
    (@section $section_type:ident { $($field:ident: $ty:ty,)* } ignore [$($retired:ident),+]) => {
        #[derive(Debug, Clone, PartialEq, Serialize)]
        pub struct $section_type { $(pub $field: $ty,)* }

        impl<'de> Deserialize<'de> for $section_type {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                // Keep the section name for RON input with explicit struct names.
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct $section_type {
                    $($field: $ty,)*
                    $(#[serde(default)] $retired: IgnoredAny,)+
                }

                let $section_type { $($field,)* $($retired: IgnoredAny,)+ } =
                    $section_type::deserialize(deserializer)?;
                Ok(Self { $($field,)* })
            }
        }
    };
}

tuning_schema! {
    production: ProductionTuning {
        cost_per_bot: u32 = 40 => ("Cost per bot", "", 1.0, 1.0, 1.0, 1_000_000.0);
        ticks_per_bot: u32 = 600 => ("Production time", "s", 1.0 / 60.0, 1.0 / 60.0, 1.0, 1_000_000_000.0);
        input_capacity: u32 = 80 => ("Input capacity", "", 1.0, 1.0, 1.0, 1_000_000.0);
        pressure_ticks: u32 = 60 => ("Expansion delay", "s", 1.0 / 60.0, 1.0 / 60.0, 1.0, 1_000_000_000.0);
        reserve_seconds: f32 = 10.0 => ("Reserve target", "s of spending", 1.0, 1.0, 0.0, 3600.0);
        gather_rate_fallback: f32 = 0.3 => ("Gather rate per Worker before measurement", "/s", 1.0, 0.05, 0.01, 1_000.0);
    }
    construction: ConstructionTuning {
        work_ticks: u32 = 1500 => ("Work duration", "s", 1.0 / 60.0, 1.0 / 60.0, 1.0, 1_000_000_000.0);
        max_health: u32 = 100 => ("Max health", "", 1.0, 1.0, 1.0, 1_000_000.0);
    }
    logistics: LogisticsTuning {
        worker_carry_capacity: u32 = 4 => ("Worker carry capacity", "", 1.0, 1.0, 1.0, 1_000_000.0);
        hauler_carry_capacity: u32 = 20 => ("Hauler carry capacity", "", 1.0, 1.0, 1.0, 1_000_000.0);
        worker_extract_per_pulse: u32 = 1 => ("Worker extract per pulse", "", 1.0, 1.0, 1.0, 1_000_000.0);
        hauler_transfer_per_pulse: u32 = 1 => ("Hauler transfer per pulse", "", 1.0, 1.0, 1.0, 1_000_000.0);
        material_work_ticks: u32 = 75 => ("Material transfer interval", "s", 1.0 / 60.0, 1.0 / 60.0, 1.0, 1_000_000_000.0);
        stockpile_capacity: u32 = 150 => ("Source Stockpile capacity", "", 1.0, 1.0, 1.0, 1_000_000.0);
        sink_capacity: u32 = 150 => ("Sink Stockpile capacity", "", 1.0, 1.0, 1.0, 1_000_000.0);
        source_proximity_radius: f32 = 384.0 => ("Source proximity radius", "world", 1.0, 16.0, 1.0, 1_000_000.0);
        bot_speed: f32 = 5.0 => ("Bot speed", "world/tick", 1.0, 0.5, 0.01, 1_000_000.0);
        corridor_cost_multiplier: f32 = 0.35 => ("Corridor cost multiplier", "", 1.0, 0.05, 0.01, 1.0);
        haul_urgency_cost: f32 = 50.0 => ("Haul cost per urgency level", "world/mineral", 1.0, 5.0, 0.0, 1_000_000.0);
        haul_growth_step: f32 = 0.25 => ("Haul Quota growth step", "of Haulers", 1.0, 0.05, 0.0, 10.0);
        haul_growth_threshold: f32 = 0.5 => ("Haul Quota growth threshold", "of added rate", 1.0, 0.05, 0.0, 10.0);
        haul_growth_retry_ticks: u32 = 3600 => ("Haul Quota growth retry", "s", 1.0 / 60.0, 1.0 / 60.0, 1.0, 1_000_000_000.0);
    }
    combat: CombatTuning {
        rout_radius: f32 = 384.0 => ("Rout strength radius", "world", 1.0, 16.0, 0.0, 1536.0);
        rout_ratio: f32 = 0.4 => ("Rout strength ratio", "", 1.0, 0.05, 0.0, 1.6);
        rout_confirm_ticks: u32 = 45 => ("Rout confirmation", "s", 1.0 / 60.0, 1.0 / 60.0, 0.0, 180.0);
        rout_min_ticks: u32 = 180 => ("Minimum rout time", "s", 1.0 / 60.0, 1.0 / 60.0, 0.0, 720.0);
        cadence_jitter: f32 = 0.1 => ("Attack cadence jitter", "", 1.0, 0.01, 0.0, 1.0);
        responders_per_defender_threat: u16 = 2 => ("Responders per hostile Defender", "", 1.0, 1.0, 0.0, 64.0);
        engage_range_factor: f32 = 2.0 => ("Engagement range multiplier", "×", 1.0, 0.1, 0.0, 8.0);
        band_depth: f32 = 32.0 => ("Engagement band depth", "world", 1.0, 1.0, 0.0, 128.0);
        strafe_speed_fraction: f32 = 0.35 => ("Strafe speed fraction", "", 1.0, 0.05, 0.0, 1.4);
        attack_range: f32 = 120.0 => ("Attack range", "world", 1.0, 8.0, 1.0, 1_000_000.0);
        attack_interval_ticks: u16 = 40 => ("Attack interval", "s", 1.0 / 60.0, 1.0 / 60.0, 1.0, 65535.0);
        structure_damage_factor: f32 = 0.25 => ("Structure damage factor", "", 1.0, 0.05, 0.0, 100.0);
        nanobot_max_health: u32 = 100 => ("Nanobot max health", "", 1.0, 1.0, 1.0, 1_000_000.0);
        base_attack: f32 = 26.0 => ("Base attack", "", 1.0, 1.0, 0.0, 1_000_000.0);
        base_defense: f32 = 10.0 => ("Base defense", "", 1.0, 1.0, 0.0, 1_000_000.0);
    }
    charge: ChargeTuning {
        max_charge: f32 = 1.0 => ("Max charge", "", 1.0, 0.05, 0.000001, MAX_CHARGE_AMOUNT);
        drain_per_tick: f32 = 0.000125 => ("Charge drain", "/s", 60.0, 0.001, 0.0, 1.0);
        pulse_interval_ticks: u16 = 150 => ("Charging interval", "s", 1.0 / 60.0, 1.0 / 60.0, 1.0, 65535.0);
        per_pulse: f32 = 0.03 => ("Per pulse", "", 1.0, 0.01, 0.000001, MAX_CHARGE_AMOUNT);
        material_per_pulse: u32 = 2 => ("Material per pulse", "", 1.0, 1.0, 1.0, 1_000_000.0);
        weakened_threshold: f32 = 0.3 => ("Weakened threshold", "", 1.0, 0.05, 0.0, MAX_CHARGE_AMOUNT);
        weakened_strength_floor: f32 = 0.4 => ("Weakened strength floor", "", 1.0, 0.05, 0.0, 2.0);
        low_threshold: f32 = 0.5 => ("Low threshold", "", 1.0, 0.05, 0.0, MAX_CHARGE_AMOUNT);
        empty_damage_interval_ticks: u8 = 6 => ("Empty charge damage interval", "s", 1.0 / 60.0, 1.0 / 60.0, 1.0, 255.0);
        empty_health_damage: u32 = 1 => ("Empty health damage", "", 1.0, 1.0, 1.0, 1_000_000.0);
        charger_capacity: u32 = 120 => ("Charger capacity", "", 1.0, 1.0, 1.0, 1_000_000.0);
        max_defenders_per_charger: u32 = 3 => ("Max defenders per charger", "", 1.0, 1.0, 1.0, 1_000_000.0);
        delivery_allowance_ticks: u32 = 780 => ("Charger delivery allowance", "s", 1.0 / 60.0, 1.0 / 60.0, 0.0, 1_000_000_000.0);
    }
    maintenance: MaintenanceTuning {
        buffer_ticks: u32 = 3600 => ("Maintenance buffer", "s", 1.0 / 60.0, 1.0 / 60.0, 1.0, 1_000_000_000.0);
        work_ticks: u32 = 30 => ("Work duration", "s", 1.0 / 60.0, 1.0 / 60.0, 1.0, 1_000_000_000.0);
        health_per_tick: u32 = 2 => ("Health per tick", "", 1.0, 1.0, 1.0, 1_000_000.0);
        degradation_per_step: u32 = 1 => ("Degradation per step", "", 1.0, 1.0, 1.0, 1_000_000.0);
        degradation_interval_ticks: u32 = 6 => ("Degradation interval", "s", 1.0 / 60.0, 1.0 / 60.0, 1.0, 1_000_000_000.0);
        needs_threshold: u32 = 1800 => ("Maintenance threshold", "s", 1.0 / 60.0, 1.0 / 60.0, 1.0, 1_000_000_000.0);
    }
    autonomy: AutonomyTuning {
        gather_weight: u32 = 1 => ("Gather weight", "", 1.0, 1.0, 1.0, 1_000_000.0);
        planned_build_weight: u32 = 1 => ("Planned build weight", "", 1.0, 1.0, 1.0, 1_000_000.0);
        maintenance_weight: u32 = 1 => ("Maintenance weight", "", 1.0, 1.0, 1.0, 1_000_000.0);
        haul_weight: u32 = 1 => ("Haul weight", "", 1.0, 1.0, 1.0, 1_000_000.0);
        terminal_fairness_promotion_ticks: u32 = 8 => ("Terminal fairness promotion passes", "passes", 1.0, 1.0, 1.0, 1_000_000_000.0);
        regional_fairness_promotion_ticks: u32 = 8 => ("Regional fairness promotion passes", "passes", 1.0, 1.0, 1.0, 1_000_000_000.0);
        lease_no_progress_ttl_ticks: u64 = 30 => ("Lease stall timeout", "s", 0.1, 0.1, 1.0, 1_000_000_000.0);
    }
    => ignore [strategy_production_mineral_threshold, strategy_hunt_remnant_base, strategy_hunt_force_weight, strategy_staging_spacing_cells, strategy_staging_arrival_fraction, controller_review_period_ticks, controller_switch_margin, controller_switch_bias, strategy_ledger_supply_weight, strategy_buffer_supply_weight, strategy_readiness_supply_target, strategy_readiness_penalty_weight, strategy_expansion_income_weight, strategy_expansion_travel_cost, strategy_expansion_haul_cost, strategy_expansion_exposure_cost, strategy_home_income_lead, strategy_mineral_reserve, strategy_charger_reserve, strategy_defender_baseline, strategy_income_spending_weight, strategy_bank_spending_seconds, strategy_production_room_cells, strategy_raid_charger_value, strategy_raid_stockpile_value, strategy_raid_facility_value, strategy_raid_vulnerability_weight, strategy_raid_base, strategy_raid_supply_cap, strategy_raid_supply_weight, strategy_raid_cargo_weight, strategy_raid_force_weight, strategy_raid_enemy_weight, strategy_raid_distance_cost, strategy_hunt_defender_value, strategy_hunt_hauler_value, strategy_hunt_worker_value, strategy_hunt_vulnerability_weight, strategy_hunt_distance_cost, strategy_force_base_weight, strategy_force_charge_weight]
    strategy: StrategyTuning {
        review_period_ticks: u64 = 30 => ("Review interval", "s", 1.0 / 60.0, 1.0 / 60.0, 1.0, 1_000_000_000.0);
        advance_ratio: f32 = 1.2 => ("Advance strength ratio", "×", 1.0, 0.05, 0.0, 100.0);
        retreat_ratio: f32 = 1.5 => ("Retreat strength ratio", "×", 1.0, 0.05, 0.0, 100.0);
        charger_reach_cells: u32 = 8 => ("Charger reach", "cells", 1.0, 1.0, 0.0, 64.0);
        strike_ratio: f32 = 0.9 => ("Strike beyond supply at army ratio", "×", 1.0, 0.05, 0.0, 100.0);
        strike_local_ratio: f32 = 1.2 => ("Strike force over the defense it meets", "×", 1.0, 0.05, 0.0, 100.0);
        strike_loss_limit: f32 = 0.4 => ("Army loss that ends a strike", "%", 100.0, 5.0, 0.0, 1.0);
        strike_charge: f32 = 0.45 => ("Mean Charge to strike", "%", 100.0, 5.0, 0.0, 1.0);
        strike_fight_ticks: u64 = 600 => ("Fight time a strike reserves", "s", 1.0 / 60.0, 1.0 / 60.0, 0.0, 1_000_000_000.0);
        depot_cells: u32 = 1 => ("Charger depot distance from stock", "cells", 1.0, 1.0, 1.0, 64.0);
        objective_distance_cells: f32 = 8.0 => ("Objective distance scale", "cells", 1.0, 1.0, 0.1, 1_000.0);
        objective_switch_margin: f32 = 1.3 => ("Objective switch margin", "×", 1.0, 0.05, 1.0, 100.0);
        facility_value: f32 = 8.0 => ("Production Facility target value", "", 1.0, 0.5, 0.0, 1_000.0);
        charger_value: f32 = 4.0 => ("Charger target value", "", 1.0, 0.5, 0.0, 1_000.0);
        stockpile_value: f32 = 3.0 => ("Stockpile target value", "", 1.0, 0.5, 0.0, 1_000.0);
        deposit_value: f32 = 4.0 => ("Neutral deposit value", "", 1.0, 0.5, 0.0, 1_000.0);
        defense_min_strength: f32 = 3.0 => ("Incursion strength", "Defenders", 1.0, 0.5, 0.0, 1_000.0);
        defense_trigger: f32 = 0.25 => ("Incursion share of army", "%", 100.0, 5.0, 0.0, 10.0);
        hunt_ratio: f32 = 0.25 => ("Hunt when opposing army below", "×", 1.0, 0.05, 0.0, 100.0);
        hunt_min_defenders: u32 = 4 => ("Defenders needed to hunt", "", 1.0, 1.0, 0.0, 1_000.0);
        hunt_cells: u32 = 6 => ("Structures hunted at once", "", 1.0, 1.0, 0.0, 64.0);
        claim_cooldown_ticks: u64 = 900 => ("Mine claim interval", "s", 1.0 / 60.0, 1.0 / 60.0, 0.0, 1_000_000_000.0);
        early_expansion_ticks: u64 = 1800 => ("Expansion starts after", "s", 1.0 / 60.0, 1.0 / 60.0, 0.0, 1_000_000_000.0);
        expansion_mines: u32 = 4 => ("Mines claimed before saturation", "", 1.0, 1.0, 0.0, 64.0);
        expansion_saturation: f32 = 0.7 => ("Mine saturation for expansion", "%", 100.0, 5.0, 0.0, 10.0);
        build_room_cells: u32 = 3 => ("Build room", "cells", 1.0, 1.0, 0.0, 64.0);
        build_room_radius_cells: u32 = 2 => ("Build room radius", "cells", 1.0, 1.0, 0.0, 64.0);
        bank_high: u32 = 120 => ("Bank that grows territory", "minerals", 1.0, 5.0, 0.0, 1_000_000.0);
        bank_low: u32 = 40 => ("Bank that shrinks territory", "minerals", 1.0, 5.0, 0.0, 1_000_000.0);
        initial_territory: u32 = 12 => ("Opening territory beyond essential paint", "tiles", 1.0, 1.0, 0.0, 1_000.0);
        claim_bank: u32 = 80 => ("Bank needed to claim a mine", "minerals", 1.0, 5.0, 0.0, 1_000_000.0);
        territory_lead: u32 = 4 => ("Defender shortfall that still grows territory", "", 1.0, 1.0, 0.0, 1_000.0);
        territory_step: u32 = 1 => ("Territory change per review", "tiles", 1.0, 1.0, 0.0, 1_000.0);
        max_paint_per_review: u32 = 64 => ("Paint per review", "cells", 1.0, 1.0, 1.0, 100_000.0);
        max_erase_per_review: u32 = 64 => ("Erasures per review", "cells", 1.0, 1.0, 1.0, 100_000.0);
    }
    presentation: PresentationTuning {
        effects_intensity: f32 = 1.0 => ("Combat effects intensity", "", 1.0, 0.1, 0.0, 4.0);
        bloom_intensity: f32 = 0.3 => ("Bloom intensity", "", 1.0, 0.05, 0.0, 1.2);
        defender_turn_rate: f32 = 720.0 => ("Defender turn rate", "°/s", 1.0, 30.0, 0.0, 2880.0);
        nanobot_turn_rate: f32 = 540.0 => ("Nanobot turn rate", "°/s", 1.0, 30.0, 0.0, 2160.0);
        aim_hold_secs: f32 = 0.6 => ("Defender aim hold", "s", 1.0, 0.05, 0.0, 2.4);
        camera_accel: f32 = 16000.0 => ("Camera accel", "", 1.0, 1.0, 0.000001, 1_000_000.0);
        camera_max_speed: f32 = 1300.0 => ("Camera max speed", "", 1.0, 1.0, 0.000001, 1_000_000.0);
        camera_friction: f32 = 50000.0 => ("Camera friction", "", 1.0, 1.0, 0.000001, 1_000_000.0);
        camera_zoom_speed: f32 = 0.15 => ("Camera zoom speed", "", 1.0, 0.01, 0.000001, 1_000_000.0);
        overlay_zoom_threshold: f32 = 8.0 => ("Overlay zoom threshold", "", 1.0, 1.0, 0.000001, 1_000_000.0);
        tactical_merge_radius_world: f32 = 2048.0 => ("Tactical merge radius world", "", 1.0, 1.0, 0.000001, 1_000_000.0);
        tactical_far_merge_radius_world: f32 = 6000.0 => ("Tactical far merge radius world", "", 1.0, 1.0, 0.000001, 1_000_000.0);
        tactical_far_merge_zoom: f32 = 16.0 => ("Tactical far merge zoom", "", 1.0, 1.0, 0.000001, 1_000_000.0);
        tactical_marker_screen_size: f32 = 32.0 => ("Tactical marker screen size", "", 1.0, 1.0, 0.000001, 1_000_000.0);
        structure_bar_width: f32 = 48.0 => ("Structure bar width", "", 1.0, 1.0, 0.000001, 1_000_000.0);
        structure_bar_height: f32 = 6.0 => ("Structure bar height", "", 1.0, 1.0, 0.000001, 1_000_000.0);
        cargo_bar_width: f32 = 32.0 => ("Cargo bar width", "", 1.0, 1.0, 0.000001, 1_000_000.0);
        cargo_bar_height: f32 = 4.0 => ("Cargo bar height", "", 1.0, 1.0, 0.000001, 1_000_000.0);
        condition_bar_width: f32 = 48.0 => ("Condition bar width", "", 1.0, 1.0, 0.000001, 1_000_000.0);
        condition_bar_height: f32 = 3.0 => ("Condition bar height", "", 1.0, 1.0, 0.000001, 1_000_000.0);
        condition_bar_gap: f32 = 2.0 => ("Condition bar gap", "", 1.0, 1.0, 0.000001, 1_000_000.0);
        structure_label_gap: f32 = 12.0 => ("Structure label gap", "", 1.0, 1.0, 0.000001, 1_000_000.0);
        cargo_label_gap: f32 = 8.0 => ("Cargo label gap", "", 1.0, 1.0, 0.000001, 1_000_000.0);
        combat_recovery_duration_secs: f32 = 0.18 => ("Combat recovery duration", "s", 1.0, 0.01, 0.000001, 1_000_000.0);
        combat_death_duration_secs: f32 = 0.32 => ("Combat death duration", "s", 1.0, 0.01, 0.000001, 1_000_000.0);
        combat_jab_distance: f32 = 12.0 => ("Combat jab distance", "", 1.0, 1.0, 0.000001, 1_000_000.0);
        combat_recoil_distance: f32 = 10.0 => ("Combat recoil distance", "", 1.0, 1.0, 0.000001, 1_000_000.0);
        combat_reaction_flash_per_hit: f32 = 0.65 => ("Combat reaction flash per hit", "", 1.0, 0.01, 0.000001, 1_000_000.0);
        combat_reaction_flash_cap: f32 = 0.9 => ("Combat reaction flash cap", "", 1.0, 0.01, 0.000001, 1_000_000.0);
        combat_structure_ring_start_radius: f32 = 18.0 => ("Combat structure ring start radius", "", 1.0, 1.0, 0.000001, 1_000_000.0);
        combat_structure_ring_end_radius: f32 = 42.0 => ("Combat structure ring end radius", "", 1.0, 1.0, 0.000001, 1_000_000.0);
        combat_structure_ring_thickness: f32 = 3.0 => ("Combat structure ring thickness", "", 1.0, 1.0, 0.000001, 1_000_000.0);
        effects_mid_zoom: f32 = 2.5 => ("Mid combat effects zoom", "", 1.0, 0.5, 0.0, 10.0);
        effects_far_zoom: f32 = 8.0 => ("Far combat effects zoom", "", 1.0, 0.5, 0.0, 32.0);
        effect_min_screen_px: f32 = 3.0 => ("Minimum combat effect size", "px", 1.0, 0.5, 0.0, 12.0);
        battle_marker_heat: f32 = 20.0 => ("Battle marker heat threshold", "", 1.0, 1.0, 0.0, 80.0);
        camera_shake_intensity: f32 = 1.0 => ("Camera shake intensity", "", 1.0, 0.1, 0.0, 4.0);
    }
}
