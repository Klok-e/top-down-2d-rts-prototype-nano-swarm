use bevy::prelude::Resource;
use serde::{
    Deserialize, Deserializer, Serialize,
    de::{Error as _, IgnoredAny},
};

use super::TuningField;
use crate::nanobot::NanobotType;

macro_rules! tuning_schema {
    ($( $(#[$section_meta:meta])* $section:ident: $section_type:ident { $( $field:ident: $ty:ty = $default:expr => ($label:literal, $unit:literal, $scale:expr, $step:expr, $min:expr, $max:expr); )* } $(=> ignore [$($retired:ident),*] $(=> added [$($added:ident),+])?)? )*) => {
        #[derive(Resource, Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
        #[serde(deny_unknown_fields)]
        pub struct Tuning { $($(#[$section_meta])* pub $section: $section_type,)* }
        $(
            tuning_schema!(@section $section_type { $($field: $ty,)* } $(ignore [$($retired),*] added [$($($added),+)?])?);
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
    (@section $section_type:ident { $($field:ident: $ty:ty,)* } ignore [$($retired:ident),*] added [$($added:ident),*]) => {
        #[derive(Debug, Clone, PartialEq, Serialize)]
        pub struct $section_type { $(pub $field: $ty,)* }

        impl<'de> Deserialize<'de> for $section_type {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                // Keep the section name for RON input with explicit struct names.
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct $section_type {
                    $(#[serde(default)] $field: Supplied<$ty>,)*
                     $(#[serde(default)] $retired: IgnoredAny,)*
                }

                 let $section_type { $($field,)* $($retired: IgnoredAny,)* } =
                    $section_type::deserialize(deserializer)?;
                $(let $added = Supplied($added.0.or_else(|| Some(<Self as Default>::default().$added)));)*
                Ok(Self {
                    $($field: $field.0.ok_or_else(|| D::Error::missing_field(stringify!($field)))?,)*
                })
            }
        }
    };
}

/// A section field that older balance files may omit.
struct Supplied<T>(Option<T>);

impl<T> Default for Supplied<T> {
    fn default() -> Self {
        Self(None)
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Supplied<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        T::deserialize(deserializer).map(|value| Self(Some(value)))
    }
}

impl ProductionTuning {
    pub fn cycle_cost(&self, kind: NanobotType) -> u32 {
        match kind {
            NanobotType::Worker | NanobotType::Hauler => self.cost_per_bot,
            NanobotType::Defender => self.defender_cost,
        }
    }

    pub fn cycle_ticks(&self, kind: NanobotType) -> u32 {
        match kind {
            NanobotType::Worker | NanobotType::Hauler => self.ticks_per_bot,
            NanobotType::Defender => self.defender_ticks,
        }
    }
}

tuning_schema! {
    production: ProductionTuning {
        cost_per_bot: u32 = 40 => ("Worker and Hauler cost", "", 1.0, 1.0, 1.0, 1_000_000.0);
        ticks_per_bot: u32 = 600 => ("Worker and Hauler production time", "s", 1.0 / 60.0, 1.0 / 60.0, 1.0, 1_000_000_000.0);
        defender_cost: u32 = 10 => ("Defender cost", "", 1.0, 1.0, 1.0, 1_000_000.0);
        defender_ticks: u32 = 180 => ("Defender production time", "s", 1.0 / 60.0, 1.0 / 60.0, 1.0, 1_000_000_000.0);
        input_capacity: u32 = 80 => ("Input capacity", "", 1.0, 1.0, 1.0, 1_000_000.0);
        pressure_ticks: u32 = 60 => ("Expansion delay", "s", 1.0 / 60.0, 1.0 / 60.0, 1.0, 1_000_000_000.0);
        reserve_seconds: f32 = 10.0 => ("Reserve target", "s of spending", 1.0, 1.0, 0.0, 3600.0);
        gather_rate_fallback: f32 = 0.3 => ("Gather rate per Worker before measurement", "/s", 1.0, 0.05, 0.01, 1_000.0);
        backlog_horizon_seconds: f32 = 60.0 => ("Work Backlog horizon", "s", 1.0, 1.0, 1.0, 3600.0);
        backlog_travel_seconds: f32 = 2.0 => ("Work Backlog walk per item", "s", 1.0, 0.5, 0.0, 600.0);
        facility_margin: f32 = 1.0 => ("Hauler cost per facility cost to expand", "×", 1.0, 0.1, 0.0, 100.0);
        // Upkeep defaults to free so balance files from before it keep an army free to keep.
        defender_upkeep_per_minute: f32 = 0.0 => ("Defender upkeep", "/min", 1.0, 0.5, 0.0, 1_000.0);
        // Seconds of upkeep kept in the Stockpiles where Haulers cannot take them.
        upkeep_reserve_seconds: f32 = 10.0 => ("Upkeep reserve", "s of upkeep", 1.0, 1.0, 0.0, 3600.0);
    }
    => ignore [saturation_seconds] => added [defender_cost, defender_ticks, backlog_horizon_seconds, backlog_travel_seconds, facility_margin, defender_upkeep_per_minute, upkeep_reserve_seconds]
    // Build costs default to free so balance files from before them keep free construction.
    construction: ConstructionTuning {
        work_ticks: u32 = 1500 => ("Work duration", "s", 1.0 / 60.0, 1.0 / 60.0, 1.0, 1_000_000_000.0);
        max_health: u32 = 100 => ("Max health", "", 1.0, 1.0, 1.0, 1_000_000.0);
        source_stockpile_cost: u32 = 0 => ("Source Stockpile cost", "", 1.0, 1.0, 0.0, 1_000_000.0);
        sink_stockpile_cost: u32 = 0 => ("Sink Stockpile cost", "", 1.0, 1.0, 0.0, 1_000_000.0);
        production_facility_cost: u32 = 0 => ("Production Facility cost", "", 1.0, 1.0, 0.0, 1_000_000.0);
        filament_cost: u32 = 0 => ("Filament cost", "", 1.0, 1.0, 0.0, 1_000_000.0);
    }
    => ignore [power_station_cost] => added [source_stockpile_cost, sink_stockpile_cost, production_facility_cost, filament_cost]
    logistics: LogisticsTuning {
        deposit_work_positions: u32 = 6 => ("Work Positions per deposit", "", 1.0, 1.0, 1.0, 1_000_000.0);
        worker_carry_capacity: u32 = 4 => ("Worker carry capacity", "", 1.0, 1.0, 1.0, 1_000_000.0);
        hauler_carry_capacity: u32 = 20 => ("Hauler carry capacity", "", 1.0, 1.0, 1.0, 1_000_000.0);
        worker_extract_per_pulse: u32 = 1 => ("Worker extract per pulse", "", 1.0, 1.0, 1.0, 1_000_000.0);
        hauler_transfer_per_pulse: u32 = 1 => ("Hauler transfer per pulse", "", 1.0, 1.0, 1.0, 1_000_000.0);
        material_work_ticks: u32 = 75 => ("Material transfer interval", "s", 1.0 / 60.0, 1.0 / 60.0, 1.0, 1_000_000_000.0);
        stockpile_capacity: u32 = 150 => ("Source Stockpile capacity", "", 1.0, 1.0, 1.0, 1_000_000.0);
        sink_capacity: u32 = 150 => ("Sink Stockpile capacity", "", 1.0, 1.0, 1.0, 1_000_000.0);
        source_proximity_radius: f32 = 384.0 => ("Source proximity radius", "world", 1.0, 16.0, 1.0, 1_000_000.0);
        bot_speed: f32 = 5.0 => ("Bot speed", "world/tick", 1.0, 0.5, 0.01, 1_000_000.0);
        haul_urgency_cost: f32 = 50.0 => ("Haul cost per urgency level", "world/mineral", 1.0, 5.0, 0.0, 1_000_000.0);
        haul_slack: f32 = 1.2 => ("Hauler slack over the estimate", "×", 1.0, 0.05, 0.0, 100.0);
        haul_stock_cost_share: f32 = 0.25 => ("Extra Hauler cost per stock moved", "×", 1.0, 0.05, 0.0, 100.0);
    }
    => ignore [corridor_cost_multiplier, haul_growth_step, haul_growth_threshold, haul_growth_retry_ticks] => added [deposit_work_positions, haul_slack, haul_stock_cost_share]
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
        defender_target_start: u32 = 16 => ("Defender Target at the start of a match", "", 1.0, 1.0, 0.0, 1_000_000.0);
        garrison_review_ticks: u32 = 300 => ("Garrison review interval", "s", 1.0 / 60.0, 1.0 / 60.0, 1.0, 1_000_000_000.0);
        front_share: f32 = 0.5 => ("Posted Defenders on the Front Cells", "%", 100.0, 5.0, 0.0, 1.0);
        skirmish_share: f32 = 0.1 => ("Defenders a Front Cell keeps in a Skirmish Party", "%", 100.0, 5.0, 0.0, 1.0);
        skirmish_max_odds: f32 = 2.0 => ("Hostile Defenders a Skirmish Party member goes in against", "", 1.0, 0.25, 0.0, 1000.0);
        threat_response_reach_cells: u32 = 3 => ("Threat response reach", "cells", 1.0, 1.0, 0.0, 1000.0);
    }
    => ignore [garrison_floor, wave_min, wave_cap, garrison_size, muster_share_per_claim, wave_ready_fraction, wave_odds, objective_retry_ticks] => added [defender_target_start, garrison_review_ticks, front_share, skirmish_share, skirmish_max_odds, threat_response_reach_cells]
    held_ground: HeldGroundTuning {
        held_attack_bonus: f32 = 0.5 => ("Held Ground attack bonus", "%", 100.0, 5.0, 0.0, 10.0);
        held_defense_bonus: f32 = 0.5 => ("Held Ground defense bonus", "%", 100.0, 5.0, 0.0, 10.0);
    }
    => ignore [] => added [held_attack_bonus, held_defense_bonus]
    // Balance files from before Filaments held ground call this section `power`.
    #[serde(default, alias = "power")]
    filament: FilamentTuning {
        filament_work_ticks: u32 = 375 => ("Filament work duration", "s", 1.0 / 60.0, 1.0 / 60.0, 1.0, 1_000_000_000.0);
        filament_health: u32 = 100 => ("Filament health", "", 1.0, 1.0, 1.0, 1_000_000.0);
        wither_ticks: u32 = 3600 => ("Withering before removal", "s", 1.0 / 60.0, 1.0 / 60.0, 1.0, 1_000_000_000.0);
    }
    => ignore [root_health, power_station_capacity, power_per_bot, power_shortfall_ticks] => added [filament_health, wither_ticks]
    // How held ground is drawn. Brightnesses are opacities over the floor.
    #[serde(default)]
    growth: GrowthTuning {
        thread_brightness: f32 = 0.35 => ("Thread brightness", "%", 100.0, 5.0, 0.0, 1.0);
        wash_brightness: f32 = 0.06 => ("Wash brightness", "%", 100.0, 1.0, 0.0, 1.0);
        wire_brightness: f32 = 0.45 => ("Live wire brightness", "%", 100.0, 5.0, 0.0, 1.0);
        withering_wire_brightness: f32 = 0.2 => ("Withering wire brightness", "%", 100.0, 5.0, 0.0, 1.0);
        capture_seconds: f32 = 10.0 => ("Capture fill-in duration", "s", 1.0, 0.5, 0.1, 600.0);
        capture_strength: f32 = 0.05 => ("Capture front brightness", "%", 100.0, 1.0, 0.0, 1.0);
        wither_strength: f32 = 0.8 => ("Withering strength", "%", 100.0, 5.0, 0.0, 1.0);
        interior_wire_dimming: f32 = 0.0 => ("Interior wire dimming", "%", 100.0, 5.0, 0.0, 1.0);
        interior_growth_dimming: f32 = 0.0 => ("Interior thread and wash dimming", "%", 100.0, 5.0, 0.0, 1.0);
        cut_off_edge_brightness: f32 = 0.7 => ("Dying ground edge brightness", "%", 100.0, 5.0, 0.0, 1.0);
        cut_off_pulse_strength: f32 = 0.2 => ("Dying ground pulse strength", "%", 100.0, 1.0, 0.0, 1.0);
        cut_off_pulse_seconds: f32 = 2.0 => ("Dying ground pulse period at first", "s", 1.0, 0.1, 0.1, 30.0);
    }
    => ignore [] => added [cut_off_edge_brightness, cut_off_pulse_strength, cut_off_pulse_seconds, thread_brightness, wash_brightness, wire_brightness, withering_wire_brightness, capture_seconds, capture_strength, wither_strength, interior_wire_dimming, interior_growth_dimming]
    // How a pending claim is drawn: hatched, with an outline. Brightnesses are
    // opacities over the floor.
    #[serde(default)]
    claim_look: ClaimLookTuning {
        stripe_brightness: f32 = 0.1 => ("Pending claim stripe brightness", "%", 100.0, 1.0, 0.0, 1.0);
        fill_brightness: f32 = 0.02 => ("Pending claim fill brightness", "%", 100.0, 1.0, 0.0, 1.0);
        outline_brightness: f32 = 0.7 => ("Pending claim outline brightness", "%", 100.0, 5.0, 0.0, 1.0);
        stripe_width: f32 = 0.12 => ("Pending claim stripe width", "% of spacing", 100.0, 1.0, 0.0, 1.0);
    }
    => ignore [] => added [stripe_brightness, fill_brightness, outline_brightness, stripe_width]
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
    => ignore [strategy_production_mineral_threshold, strategy_hunt_remnant_base, strategy_hunt_force_weight, strategy_staging_spacing_cells, strategy_staging_arrival_fraction, controller_review_period_ticks, controller_switch_margin, controller_switch_bias, strategy_ledger_supply_weight, strategy_buffer_supply_weight, strategy_readiness_supply_target, strategy_readiness_penalty_weight, strategy_expansion_income_weight, strategy_expansion_travel_cost, strategy_expansion_haul_cost, strategy_expansion_exposure_cost, strategy_home_income_lead, strategy_mineral_reserve, strategy_defender_baseline, strategy_income_spending_weight, strategy_bank_spending_seconds, strategy_production_room_cells, strategy_raid_stockpile_value, strategy_raid_facility_value, strategy_raid_vulnerability_weight, strategy_raid_base, strategy_raid_supply_cap, strategy_raid_supply_weight, strategy_raid_cargo_weight, strategy_raid_force_weight, strategy_raid_enemy_weight, strategy_raid_distance_cost, strategy_hunt_defender_value, strategy_hunt_hauler_value, strategy_hunt_worker_value, strategy_hunt_vulnerability_weight, strategy_hunt_distance_cost, strategy_force_base_weight]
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
        wheel_hold_seconds: f32 = 0.35 => ("Hold to open the Stronghold menu", "s", 1.0, 0.05, 0.05, 5.0);
    }
}
