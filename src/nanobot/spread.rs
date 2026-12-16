//! The cosmetic nudge of a Defender holding its post.

/// Per-tick velocity nudge magnitude applied to a Defender settling into its
/// post. Sized near the physical de-clumper's separation force so the two
/// compose at the same scale.
pub const BOT_SPREAD_FORCE: f32 = 1.5;
