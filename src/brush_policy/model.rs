//! A trained policy: an ONNX network run on the CPU and its manifest.

use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
};

use rand::{RngExt, rngs::StdRng};
use serde::{Deserialize, Serialize};
use tract_onnx::prelude::*;

use super::{BrushAction, CELLS, InputNames, SIDE};
use crate::{intent::IntentKind, tuning::Tuning};

/// What a model was trained on, and how it got there.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Manifest {
    /// Balance in the form of [`gameplay_balance`].
    pub balance: serde_json::Value,
    /// The inputs the network reads, in its order.
    pub observation: ModelInputs,
    /// Revision, settings, seeds and outcomes of the training run.
    #[serde(flatten)]
    pub training: serde_json::Map<String, serde_json::Value>,
}

/// Names of a network's planes and scalars, in the order it reads them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelInputs {
    pub planes: Vec<String>,
    pub scalars: Vec<String>,
}

/// The tuning that decides how the game plays, which a policy adapts to.
/// Presentation is not part of it.
pub fn gameplay_balance(tuning: &Tuning) -> serde_json::Value {
    let mut balance = serde_json::to_value(tuning).expect("tuning serializes");
    if let Some(sections) = balance.as_object_mut() {
        sections.remove("presentation");
    }
    balance
}

#[derive(Debug, thiserror::Error)]
pub enum ModelError {
    #[error("cannot read {path}: {error}", path = path.display())]
    Read { path: PathBuf, error: io::Error },
    #[error("invalid manifest {path}: {error}", path = path.display())]
    Manifest {
        path: PathBuf,
        error: serde_json::Error,
    },
    #[error("the model reads the {kind} {name}, which the game neither encodes nor retires")]
    UnknownInput { kind: &'static str, name: String },
    #[error("cannot load {path}: {error:#}", path = path.display())]
    Network { path: PathBuf, error: TractError },
}

/// Where each input a network reads lies in the game's encoded observation.
#[derive(Debug, Clone)]
struct Feed {
    /// Planes in the game's observation, before its scalars.
    encoded_planes: usize,
    /// The game's plane for each of the network's, `None` for a retired one.
    planes: Vec<Option<usize>>,
    /// The game's scalar for each of the network's, `None` for a retired one.
    scalars: Vec<Option<usize>>,
}

impl Feed {
    fn new(inputs: &ModelInputs, names: InputNames<'_>) -> Result<Self, ModelError> {
        let resolve = |kind, wanted: &[String], encoded: &[&str], retired: &[&str]| {
            wanted
                .iter()
                .map(|name| match encoded.iter().position(|it| it == name) {
                    Some(index) => Ok(Some(index)),
                    None if retired.contains(&name.as_str()) => Ok(None),
                    None => Err(ModelError::UnknownInput {
                        kind,
                        name: name.clone(),
                    }),
                })
                .collect::<Result<Vec<_>, _>>()
        };
        Ok(Self {
            encoded_planes: names.planes.len(),
            planes: resolve("plane", &inputs.planes, names.planes, names.retired_planes)?,
            scalars: resolve(
                "scalar",
                &inputs.scalars,
                names.scalars,
                names.retired_scalars,
            )?,
        })
    }

    /// The network's planes, then its scalars, read from the encoded `input`.
    fn read(&self, input: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.planes.len() * CELLS + self.scalars.len());
        for plane in &self.planes {
            match plane {
                Some(plane) => out.extend_from_slice(&input[plane * CELLS..(plane + 1) * CELLS]),
                None => out.resize(out.len() + CELLS, 0),
            }
        }
        let scalars = &input[self.encoded_planes * CELLS..];
        out.extend(
            self.scalars
                .iter()
                .map(|scalar| scalar.map_or(0, |it| scalars[it])),
        );
        out
    }
}

/// Weights and manifest, immutable once loaded.
pub struct BrushModel {
    network: Arc<TypedRunnableModel>,
    manifest: Manifest,
    feed: Feed,
}

impl std::fmt::Debug for BrushModel {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("BrushModel")
            .field("observation", &self.manifest.observation)
            .finish_non_exhaustive()
    }
}

impl BrushModel {
    /// The released policy, which the game plays by default.
    pub fn released() -> Arc<Self> {
        static RELEASED: OnceLock<Arc<BrushModel>> = OnceLock::new();
        RELEASED
            .get_or_init(|| {
                let model = Self::parse(
                    include_bytes!("../../assets/policy/brush_policy.onnx"),
                    include_bytes!("../../assets/policy/brush_policy.json"),
                    Path::new("assets/policy/brush_policy.onnx"),
                    InputNames::ENCODED,
                );
                Arc::new(model.expect("the released policy loads"))
            })
            .clone()
    }

    /// Load the network at `path` and the manifest beside it, named like the
    /// network with a `json` extension, to read the game's observation.
    pub fn load(path: &Path) -> Result<Self, ModelError> {
        Self::load_for(path, InputNames::ENCODED)
    }

    /// Load as [`Self::load`] does, for an observation that encodes `names`.
    /// The network reads the inputs its manifest names, in the manifest's
    /// order; a retired input reads as zeros.
    pub fn load_for(path: &Path, names: InputNames<'_>) -> Result<Self, ModelError> {
        let read = |path: &Path| {
            fs::read(path).map_err(|error| ModelError::Read {
                path: path.to_path_buf(),
                error,
            })
        };
        Self::parse(
            &read(path)?,
            &read(&path.with_extension("json"))?,
            path,
            names,
        )
    }

    /// `path` names the network in errors.
    fn parse(
        network: &[u8],
        manifest: &[u8],
        path: &Path,
        names: InputNames<'_>,
    ) -> Result<Self, ModelError> {
        let manifest: Manifest =
            serde_json::from_slice(manifest).map_err(|error| ModelError::Manifest {
                path: path.with_extension("json"),
                error,
            })?;
        let feed = Feed::new(&manifest.observation, names)?;
        let network = load_network(network, &feed).map_err(|error| ModelError::Network {
            path: path.to_path_buf(),
            error,
        })?;
        Ok(Self {
            network,
            manifest,
            feed,
        })
    }

    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    /// Whether the model was trained under `tuning`'s gameplay balance.
    pub fn matches_balance(&self, tuning: &Tuning) -> bool {
        self.manifest.balance == gameplay_balance(tuning)
    }

    /// Choose distinct legal edits for an encoded observation.
    pub fn choose(&self, input: &[u8], rng: &mut StdRng) -> Vec<BrushAction> {
        match self.logits(input) {
            Ok((edits, stop)) => sample(input, &edits, stop, rng),
            Err(error) => {
                log::error!("brush policy inference failed: {error:#}");
                Vec::new()
            }
        }
    }

    /// The bytes the network reads from the encoded observation `input`: the
    /// manifest's planes, then its scalars, each in the manifest's order, with
    /// zeros for retired inputs.
    pub fn read(&self, input: &[u8]) -> Vec<u8> {
        self.feed.read(input)
    }

    /// Edit logits and the decision's stop logit.
    fn logits(&self, input: &[u8]) -> TractResult<(Vec<f32>, f32)> {
        let read = self.read(input);
        let scaled: Vec<f32> = read.iter().map(|&byte| f32::from(byte) / 255.0).collect();
        let (planes, scalars) = scaled.split_at(self.feed.planes.len() * CELLS);
        let planes = Tensor::from_shape(&[1, self.feed.planes.len(), SIDE, SIDE], planes)?;
        let scalars = Tensor::from_shape(&[1, self.feed.scalars.len()], scalars)?;
        let output = self
            .network
            .run(tvec!(planes.into_tvalue(), scalars.into_tvalue()))?;
        let values = |index: usize| -> TractResult<Vec<f32>> {
            Ok(output[index]
                .to_plain_array_view::<f32>()?
                .iter()
                .copied()
                .collect())
        };
        let stop = values(1)?;
        anyhow::ensure!(
            stop.len() == 1,
            "the network has {} stop logits",
            stop.len()
        );
        let edits = values(0)?;
        anyhow::ensure!(
            edits.len() == BrushAction::COUNT,
            "the network has {} edit logits",
            edits.len()
        );
        Ok((edits, stop[0]))
    }
}

fn load_network(mut contents: &[u8], feed: &Feed) -> TractResult<Arc<TypedRunnableModel>> {
    tract_onnx::onnx()
        .model_for_read(&mut contents)?
        // The value output only serves training.
        .with_outputs_by_name(["edits", "stop"])?
        .with_input_fact(0, f32::fact([1, feed.planes.len(), SIDE, SIDE]).into())?
        .with_input_fact(1, f32::fact([1, feed.scalars.len()]).into())?
        .into_optimized()?
        .into_runnable()
}

/// Whether the write rules accept each edit: erasing own paint, or painting
/// reachable ground.
fn legal(input: &[u8], action: usize) -> bool {
    const REACHABLE: usize = IntentKind::COUNT * CELLS;
    input[action] > 0 || input[REACHABLE + action % CELLS] > 0
}

/// Draw edits one at a time until a stop. Every draw stops with the stop
/// logit's probability, so the number of edits is geometric; otherwise it
/// takes a legal edit not yet chosen, in proportion to its weight.
fn sample(input: &[u8], edits: &[f32], stop: f32, rng: &mut StdRng) -> Vec<BrushAction> {
    let mut open: Vec<usize> = (0..BrushAction::COUNT)
        .filter(|&action| legal(input, action))
        .collect();
    let stop_chance = 1.0 / (1.0 + (-f64::from(stop)).exp());
    let peak = open
        .iter()
        .map(|&action| edits[action])
        .fold(f32::NEG_INFINITY, f32::max);
    let weight = |logit: f32| f64::from(logit - peak).exp();
    let mut total: f64 = open.iter().map(|&action| weight(edits[action])).sum();
    let mut chosen = Vec::new();
    while !open.is_empty() && rng.random::<f64>() >= stop_chance {
        let mut draw = rng.random::<f64>() * total;
        // Rounding can leave the draw past the last weight.
        let position = open
            .iter()
            .position(|&action| {
                draw -= weight(edits[action]);
                draw < 0.0
            })
            .unwrap_or(open.len() - 1);
        let action = open.remove(position);
        total -= weight(edits[action]);
        chosen.extend(BrushAction::from_index(action));
    }
    chosen
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::brush_policy::INPUT_BYTES;
    use rand::SeedableRng;

    fn reachable_input() -> Vec<u8> {
        let mut input = vec![0; INPUT_BYTES];
        // Two reachable cells, and own Gather paint outside the reachable map.
        input[IntentKind::COUNT * CELLS + 3] = 255;
        input[IntentKind::COUNT * CELLS + 4] = 255;
        input[7] = 255;
        input
    }

    /// Two reachable cells for every kind, and the own paint.
    const LEGAL: usize = 2 * IntentKind::COUNT + 1;

    #[test]
    fn sampling_stays_legal_distinct_and_repeatable_with_no_cap() {
        let input = reachable_input();
        let edits = vec![0.0; BrushAction::COUNT];
        let draw = |seed| sample(&input, &edits, -40.0, &mut StdRng::seed_from_u64(seed));
        for seed in 0..50 {
            let chosen = draw(seed);
            assert_eq!(chosen, draw(seed));
            // An unlikely stop leaves no legal edit undrawn.
            assert_eq!(chosen.len(), LEGAL);
            let distinct: std::collections::BTreeSet<_> = chosen.iter().copied().collect();
            assert_eq!(distinct.len(), chosen.len());
            assert!(chosen.iter().all(|action| legal(&input, action.index())));
        }
        assert_ne!(draw(0), draw(1));
    }

    #[test]
    fn a_likely_stop_waits_and_an_even_one_averages_one_edit() {
        let input = reachable_input();
        let edits = vec![0.0; BrushAction::COUNT];
        let mut rng = StdRng::seed_from_u64(1);
        assert!(sample(&input, &edits, 40.0, &mut rng).is_empty());
        let draws = 4_000;
        let total: usize = (0..draws)
            .map(|_| sample(&input, &edits, 0.0, &mut rng).len())
            .sum();
        let mean = total as f64 / f64::from(draws);
        // Geometric with an even stop: one edit on average, slightly fewer
        // because only nine edits are legal.
        assert!((0.9..1.05).contains(&mean), "{mean}");
    }

    #[test]
    fn only_gameplay_tuning_makes_a_balance_different() {
        let tuning = Tuning::default();
        let mut changed = tuning.clone();
        changed.presentation.bloom_intensity += 0.1;
        assert_eq!(gameplay_balance(&tuning), gameplay_balance(&changed));
        changed.combat.base_attack += 1.0;
        assert_ne!(gameplay_balance(&tuning), gameplay_balance(&changed));
    }
}
