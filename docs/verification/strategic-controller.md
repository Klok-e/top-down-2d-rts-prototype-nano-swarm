# Strategic Controller verification

Standard's opponent and both AI Battle swarms use the same Strategic Controller. Its observable contract spans the intent it owns and the work its Nanobots carry out. [Supply Edge decision](../adr/0047-stage-at-the-supply-edge-and-strike-within-charge.md)

| Behavior | Evidence |
| --- | --- |
| Each swarm edits only its own paint, including cells where foreign paint overlaps it, and applying its edits changes no resources. | [`reviews_reconcile_own_paint_even_where_foreign_paint_overlaps`](../../src/strategic_controller/tests.rs) and [`strategic_adapter_applies_only_its_owners_intent_without_mutating_resources`](../../tests/behavior/strategic_runtime.rs) |
| Once the match finishes, the controller skips its review and emits no edits. A requested review restarts the regular review period, and live tuning changes prompt a review for both swarms. | [`finished_matches_do_not_review_even_when_requested` and `forced_review_restarts_the_regular_review_period`](../../src/strategic_controller/tests.rs), and [`live_controller_tuning_reviews_both_swarms_between_regular_reviews`](../../tests/behavior/autonomy_tuning.rs) |
| Distances follow the terrain. Required paint never crosses a wall that separates the swarms, and a mine's Logistics Corridor reaches home around a rock. | [Terrain graph tests](../../src/strategic_controller/terrain.rs), and [`required_paint_does_not_cross_a_wall_separating_the_swarms` and `mine_corridor_connects_home_around_a_rock`](../../src/strategic_controller/tests.rs) |
| The home mine keeps Gather paint and owned structures keep their Build footprints. Every own Charger, built or planned, keeps Defend paint, since a Charger serves only on its owner's Defend paint. Reviews preserve live construction. | [`home_mine_and_owned_building_footprints_keep_their_support_paint`](../../src/strategic_controller/tests.rs), [`controller_retains_both_cells_under_a_charger_plan`](../../tests/playtest/opponent_gameplay_loop.rs), and [`strategic_reviews_preserve_live_facility_construction_work`](../../tests/playtest/structure_paint.rs) |
| Charger planning supports the opening army through controller reviews, so Defenders recharge before they run empty. | [`supported_opening_recharges_before_depletion_through_controller_reviews`](../../tests/playtest/opponent_gameplay_loop.rs) |
| Banked expansion beyond the expansion target waits for Mine Saturation, while a deposit the Frontline holds with local superiority is claimed regardless. An exhausted mine is replaced and its Corridor reconciled in the same review, and a stocked swarm replaces an exhausted home mine. Build room stays in place as the bank changes. | [`banked_expansion_waits_for_saturation_at_the_mine_target`, `frontline_claims_a_held_deposit_before_economic_expansion_is_allowed`, `replacing_an_exhausted_mine_reconciles_its_corridor_in_the_same_review`, and `build_room_preserves_the_base_site_as_the_bank_changes`](../../src/strategic_controller/tests.rs), and [`strategic_economy_replaces_an_exhausted_home_mine_when_stock_can_fund_expansion`](../../tests/playtest/opponent_gameplay_loop.rs) |
| The Frontline advances one cell with local superiority and falls back when outnumbered. A charged army that outnumbers the opposition strikes from the Supply Edge and withdraws once its Charge window ends. | [`frontline_advances_with_local_superiority_and_falls_back_when_outnumbered` and `frontline_strikes_from_supply_and_withdraws_when_the_charge_window_ends`](../../src/strategic_controller/tests.rs) |
| An attack on a mine draws Relief, which a winnable fight carries to the mine and back. A Worker crossing a mine draws a local response without moving the offensive Frontline. | [Local defense playtests](../../tests/playtest/strategic_local_defense.rs) |
| Banked minerals add Surplus Growth territory, which raises Defender Population Demand without a Charger. | [`banking_minerals_creates_defender_demand_without_a_charger`](../../tests/playtest/opponent_gameplay_loop.rs) |

## Observed self-play

AI Battles ran headless with the tracked balance configuration for up to thirty simulated minutes (108,000 fixed ticks) on Standard and Flanks. The previous controller's four fifteen-minute battles on seeds 11 and 42 ended undecided, and neither side dealt any effective damage. With the current controller, 13 of the 24 battles below ended within fifteen minutes.

| Seeds | Battles | Ended in Swarm Elimination | Median time to elimination | Range | Wins, swarm 0 / 1 |
| --- | ---: | ---: | ---: | ---: | ---: |
| 11, 42, 7, 23, 99, 1234 | 12 | 11 | 1,077 s | 488–1,632 s | 6 / 5 |
| 5, 8, 13, 21, 34, 55 | 12 | 11 | 771 s | 476–1,623 s | 6 / 5 |

At thirty minutes, Standard seed 42 was still even, with 56 and 65 Defenders, while in Standard seed 21 swarm 1 led 69 Defenders to 17 but had not yet destroyed the remaining structures. At 60% of the time to elimination, the eventual winner had gathered more minerals in 15 of the 22 decided battles. From ten to twenty-five minutes, surviving swarms averaged 5 to 7 Haulers and 6 to 8 Workers. [AI Battle recording guide](../ai-battle.md)

Observations of earlier controller revisions are recorded in Git at `60c9b0d:docs/verification/strategic-controller.md`. The [AI Battle guide](../ai-battle.md) describes how to run self-play and interpret new recordings.

Actual novice difficulty remains unverified by human play in Standard.
