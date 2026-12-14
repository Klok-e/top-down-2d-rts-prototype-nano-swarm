mod values;

pub use values::*;

use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use bevy::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize)]
pub struct TuningField {
    pub key: &'static str,
    pub group: &'static str,
    pub label: &'static str,
    pub unit: &'static str,
    pub step: f64,
    /// Display units per native unit.
    pub scale: f64,
    pub min: f64,
    pub max: f64,
}

#[derive(Debug, Clone, Resource)]
pub struct TuningStore {
    path: PathBuf,
}

impl TuningStore {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    pub fn default_path() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("config/balance.ron")
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn load(path: impl Into<PathBuf>) -> Result<(Self, Tuning), String> {
        let store = Self::new(path);
        let contents = fs::read_to_string(&store.path)
            .map_err(|error| format!("Cannot read {}: {error}", store.path.display()))?;
        let tuning: Tuning = ron::from_str(&contents)
            .map_err(|error| format!("Invalid {}: {error}", store.path.display()))?;
        tuning.validate()?;
        Ok((store, tuning))
    }

    pub fn save(&self, tuning: &Tuning) -> Result<(), String> {
        tuning.validate()?;
        let contents = ron::ser::to_string_pretty(tuning, ron::ser::PrettyConfig::default())
            .map_err(|error| format!("Cannot encode tuning: {error}"))?;
        static SEQUENCE: AtomicU64 = AtomicU64::new(0);
        let file_name = self
            .path
            .file_name()
            .ok_or("Tuning path must name a file")?;
        let parent = self
            .path
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let temporary = parent.join(format!(
            ".{}.{}.{}.tmp",
            file_name.to_string_lossy(),
            std::process::id(),
            SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        let result = (|| {
            let mut file = OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(&temporary)?;
            file.write_all(contents.as_bytes())?;
            file.sync_all()?;
            fs::rename(&temporary, &self.path)
        })();
        if let Err(error) = result {
            let _ = fs::remove_file(&temporary);
            return Err(format!("Cannot save {}: {error}", self.path.display()));
        }
        Ok(())
    }
}

#[derive(Debug, Default, Clone, Copy, Resource, Serialize, Deserialize)]
pub struct TuningRevision {
    pub revision: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TuningEdit {
    pub fixed_tick: u64,
    pub revision: u64,
    pub key: String,
    pub old_value: f64,
    pub value: f64,
}

#[derive(Debug, Default, Clone, Resource)]
pub struct TuningJournal {
    pub entries: Vec<TuningEdit>,
}

pub type TuningReconciler = fn(&mut World, &Tuning, &Tuning);

#[derive(Default, Resource)]
pub struct TuningReconciliation(pub Vec<TuningReconciler>);

pub fn default_path() -> PathBuf {
    TuningStore::default_path()
}

pub fn fixed_tick(world: &World) -> u64 {
    world
        .get_resource::<Time<Fixed>>()
        .map_or(0, elapsed_fixed_ticks)
}

pub(crate) fn elapsed_fixed_ticks(time: &Time<Fixed>) -> u64 {
    (time.elapsed().as_nanos() / time.timestep().as_nanos()) as u64
}

pub fn set_value(world: &mut World, key: &str, value: f64) -> Result<u64, String> {
    let old = world
        .get_resource::<Tuning>()
        .ok_or("Tuning is not initialized")?
        .clone();
    let next = old.with_value(key, value)?;
    let store = world
        .get_resource::<TuningStore>()
        .ok_or("Tuning store is not initialized")?;
    let revision = world
        .get_resource::<TuningRevision>()
        .map_or(0, |revision| revision.revision);
    if old == next {
        return Ok(revision);
    }
    let revision = revision.checked_add(1).ok_or("Tuning revision exhausted")?;
    let tick = fixed_tick(world);
    store.save(&next)?;
    let old_value = old.get(key).expect("validated key");
    let value = next.get(key).expect("validated key");
    world.insert_resource(next.clone());
    world.insert_resource(TuningRevision { revision });
    world.init_resource::<TuningJournal>();
    world
        .resource_mut::<TuningJournal>()
        .entries
        .push(TuningEdit {
            fixed_tick: tick,
            revision,
            key: key.into(),
            old_value,
            value,
        });
    let callbacks = world
        .get_resource::<TuningReconciliation>()
        .map(|hooks| hooks.0.clone())
        .unwrap_or_default();
    for callback in callbacks {
        callback(world, &old, &next);
    }
    Ok(revision)
}

pub fn rescale_ticks(value: u32, old_duration: u32, new_duration: u32) -> u32 {
    if old_duration == 0 {
        return value;
    }
    (value as f64 * new_duration as f64 / old_duration as f64).round() as u32
}

impl Tuning {
    fn validate_relationships(&self) -> Result<(), String> {
        if self
            .production
            .cost_per_bot
            .max(self.production.defender_cost)
            > self.production.input_capacity
        {
            return Err("Production input capacity must cover any Nanobot Type".into());
        }
        if self.maintenance.needs_threshold > self.maintenance.buffer_ticks {
            return Err("Maintenance threshold must not exceed its buffer".into());
        }
        let station_capacity = self.power.power_station_capacity as f32;
        if self.charge.minerals_per_full_charge > station_capacity {
            return Err("Power Station capacity must cover one full Charge".into());
        }
        if self.power.power_per_bot > station_capacity {
            return Err("Power Station capacity must cover one produced nanobot".into());
        }
        if self.presentation.effects_far_zoom < self.presentation.effects_mid_zoom {
            return Err("Far combat effects zoom must be at or above mid zoom".into());
        }
        if self.presentation.tactical_far_merge_zoom < self.presentation.overlay_zoom_threshold {
            return Err("Far merge zoom must not be below overlay zoom".into());
        }
        if self.presentation.combat_reaction_flash_cap > 1.0
            || self.presentation.combat_reaction_flash_per_hit > 1.0
        {
            return Err("Combat flash intensity must not exceed one".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestDirectory(PathBuf);

    impl TestDirectory {
        fn new() -> Self {
            static SEQUENCE: AtomicU64 = AtomicU64::new(0);
            let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(
                ".tmp/live-tuning-core-test-{}-{}",
                std::process::id(),
                SEQUENCE.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn store(&self) -> TuningStore {
            TuningStore::new(self.0.join("balance.ron"))
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[test]
    fn displayed_duration_and_rate_edits_preserve_native_units_and_reject_invalid_values() {
        let tuning = Tuning::default();
        let changed = tuning
            .with_value("combat.attack_interval_ticks", 0.75)
            .unwrap();
        assert_eq!(changed.combat.attack_interval_ticks, 45);
        assert_eq!(changed.get("combat.attack_interval_ticks"), Some(0.75));
        let changed = tuning.with_value("charge.drain_per_tick", 0.009).unwrap();
        assert!((changed.charge.drain_per_tick - 0.00015).abs() < 0.00000001);
        for (key, value) in [
            ("combat.attack_interval_ticks", 0.001),
            ("combat.attack_interval_ticks", 0.0),
            ("combat.attack_interval_ticks", 2_000.0),
            ("production.cost_per_bot", 81.0),
            ("charge.minerals_per_full_charge", 121.0),
            ("charge.drain_per_tick", 61.0),
            ("logistics.bot_speed", f64::NAN),
            ("logistics.bot_speed", f64::INFINITY),
            ("missing.field", 5.0),
        ] {
            assert!(tuning.with_value(key, value).is_err(), "{key}: {value}");
        }
    }

    #[test]
    fn retired_tuning_fields_are_discarded_and_other_unknown_fields_stay_invalid() {
        let directory = TestDirectory::new();
        let store = directory.store();
        let current = Tuning::default();
        store.save(&current).unwrap();
        let new_tuning = fs::read_to_string(store.path()).unwrap();
        let retired = [
            ("strategy_production_mineral_threshold", "90"),
            ("strategy_hunt_remnant_base", "500.0"),
            ("strategy_hunt_force_weight", "0.04"),
        ];
        let mut autonomy = String::from("autonomy: (");
        for (field, value) in retired {
            autonomy.push_str(&format!("{field}: {value},"));
        }
        let with_retired = new_tuning.replacen("autonomy: (", &autonomy, 1);
        fs::write(store.path(), with_retired).unwrap();
        let (_, loaded) = TuningStore::load(store.path()).unwrap();
        assert_eq!(current, loaded);
        for (field, _) in retired {
            let key = format!("autonomy.{field}");
            assert!(loaded.get(&key).is_none());
            assert!(loaded.with_value(&key, 1.0).is_err());
            assert!(Tuning::fields().iter().all(|field| field.key != key));
        }

        store.save(&loaded).unwrap();
        assert_eq!(fs::read_to_string(store.path()).unwrap(), new_tuning);
        let unknown = new_tuning.replacen("autonomy: (", "autonomy: (unknown_option: 90,", 1);
        fs::write(store.path(), unknown).unwrap();
        assert!(
            TuningStore::load(store.path())
                .unwrap_err()
                .contains("unknown_option")
        );
    }

    #[test]
    fn balance_files_with_retired_charge_keys_load_new_charge_keys_from_defaults() {
        let directory = TestDirectory::new();
        let store = directory.store();
        let current = Tuning::default();
        store.save(&current).unwrap();
        let new_tuning = fs::read_to_string(store.path()).unwrap();
        let charge = &current.charge;
        let old_charge = format!(
            "charge: (max_charge: {:?}, drain_per_tick: {:?}, pulse_interval_ticks: {}, \
             per_pulse: 0.03, material_per_pulse: 2, weakened_threshold: 0.3, \
             weakened_strength_floor: 0.4, low_threshold: 0.5, empty_damage_interval_ticks: 6, \
             empty_health_damage: 1, charger_capacity: 20, max_defenders_per_charger: 3, \
             delivery_allowance_ticks: 780),",
            charge.max_charge, charge.drain_per_tick, charge.pulse_interval_ticks,
        );
        let start = new_tuning.find("charge: (").unwrap();
        let end = start + new_tuning[start..].find("),").unwrap() + 2;
        let mut old_tuning = new_tuning.clone();
        old_tuning.replace_range(start..end, &old_charge);
        // Files from before the power network have no power section.
        let start = old_tuning.find("power: (").unwrap();
        let end = start + old_tuning[start..].find("),").unwrap() + 2;
        old_tuning.replace_range(start..end, "");
        // Nor build costs.
        let build_costs = [
            "source_stockpile_cost:",
            "sink_stockpile_cost:",
            "production_facility_cost:",
            "charger_cost:",
            "power_station_cost:",
            "filament_cost:",
        ];
        let old_tuning = old_tuning
            .lines()
            .filter(|line| {
                !build_costs
                    .iter()
                    .any(|key| line.trim_start().starts_with(key))
            })
            .collect::<Vec<_>>()
            .join("\n");
        fs::write(store.path(), old_tuning).unwrap();
        let (_, loaded) = TuningStore::load(store.path()).unwrap();
        assert_eq!(current, loaded);

        let previous_power = new_tuning
            .lines()
            .filter(|line| {
                !["filament_health:", "root_health:"]
                    .iter()
                    .any(|key| line.trim_start().starts_with(key))
            })
            .collect::<Vec<_>>()
            .join("\n");
        fs::write(store.path(), &previous_power).unwrap();
        let (_, loaded) = TuningStore::load(store.path()).unwrap();
        assert_eq!(current, loaded);
        let missing_kept_power = previous_power
            .lines()
            .filter(|line| !line.trim_start().starts_with("filament_work_ticks:"))
            .collect::<Vec<_>>()
            .join("\n");
        fs::write(store.path(), missing_kept_power).unwrap();
        assert!(
            TuningStore::load(store.path())
                .unwrap_err()
                .contains("filament_work_ticks")
        );

        let missing_kept_key = new_tuning
            .lines()
            .filter(|line| !line.trim_start().starts_with("max_charge:"))
            .collect::<Vec<_>>()
            .join("\n");
        fs::write(store.path(), missing_kept_key).unwrap();
        assert!(
            TuningStore::load(store.path())
                .unwrap_err()
                .contains("max_charge")
        );
    }

    #[test]
    fn store_requires_complete_valid_configuration() {
        let directory = TestDirectory::new();
        let store = directory.store();
        assert!(TuningStore::load(store.path()).is_err());
        fs::write(store.path(), "(production: (cost_per_bot: 12))").unwrap();
        assert!(TuningStore::load(store.path()).is_err());
        fs::write(store.path(), "invalid ron").unwrap();
        assert!(TuningStore::load(store.path()).is_err());
        let mut invalid = Tuning::default();
        invalid.production.cost_per_bot = 81;
        fs::write(store.path(), ron::to_string(&invalid).unwrap()).unwrap();
        assert!(TuningStore::load(store.path()).is_err());
    }
}
