---
status: superseded in part by ADR-0072
---

# The Held Ground buff replaces Charge and Chargers

The Charger, its planning and Build Cost, its sprites and fixtures, its charging radius and ring, its pulses and their mineral cost, the draining Charge buff and the defense bonus inside its radius are removed (#166). In their place a Defender has the **Held Ground buff**: `held_attack_bonus` and `held_defense_bonus` (both initially +50%) on every tick in which it stands on its swarm's live ground. The buff ends the moment the Defender leaves live ground or the ground under it is cut off, and nothing carries over.

- Spending Capacity loses its Charge term. The Charge tuning fields, `charger_cost` and `charger_min_uncovered_defenders` are retired; `held_attack_bonus` and `held_defense_bonus` live in the `held_ground` tuning section.
- Swarm Elimination no longer counts Chargers; Production Facilities, Stockpiles and Power Stations remain the structures that keep a swarm alive.
- The core drawn on a Defender shows the buff, bright while buffed and dim otherwise, and the charging radius ring is gone.
- Statistics and agent control lose their Charger and Charge fields. The Strategic Controller's observation no longer encodes its Charger and Charge inputs: they are retired inputs ([ADR 0067](0067-a-model-reads-its-inputs-by-name.md)), which a model that names them, the released policy included, reads as zeros.
- Rejoin joins every connected group of Filaments, Power Stations and Production Facilities, and every planned structure other than a Filament stands on live ground ([ADR 0063](0063-hold-ground-with-filaments-from-a-root.md)).

This supersedes [ADR 0049](0049-ninety-second-charge.md) and [ADR 0052](0052-measure-charge-demand.md). With [ADR 0063](0063-hold-ground-with-filaments-from-a-root.md) it replaces the Charger, Charge, radius and Charge-cycle decisions of ADR 0055, the Charger Build Cost of ADR 0056, the Charger mention in ADR 0045, the Charger mentions in ADR 0034, ADR 0041 and ADR 0057, and the Charge tuning and planner interfaces.
