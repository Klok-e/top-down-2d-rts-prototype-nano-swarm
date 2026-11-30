---
name: improve-codebase-architecture
disable-model-invocation: true
description: Scan a codebase for deepening opportunities, present them as a visual HTML report, then grill through whichever one you pick.
---

# Improve Codebase Architecture

Surface architectural friction and propose **deepening opportunities**: refactors that turn shallow modules into deep ones. The aim is testability and AI-navigability.

This command is _informed_ by the project's domain model and built on a shared design vocabulary:

- Read and follow the `codebase-design` skill instructions for the architecture vocabulary and principles, and use its terms exactly in every suggestion.
- The domain language in `GLOSSARY.md` gives names to good seams; ADRs in `docs/adr/` record decisions this command should not re-litigate.

## Process

### 1. Explore

**Scope before you scan: YAGNI.** Deepening a module pays off by making future changes to it easier, so put extra weight on the parts of the codebase that have recently changed. Decide *where* to look before you look:

- If the user named a direction (a module, a subsystem, a pain point), take it, and skip the inference below.
- Otherwise, walk back a good stretch of the commit history (`git log --oneline`) to find the codebase's hot spots, the files and areas that keep coming up, and let those paths pull your attention first. If the changes are scattered with no clear hot spot, widen the net.

Then spawn a sub-agent to walk the codebase. Don't follow rigid heuristics; explore organically and note where you experience friction:

- Where does understanding one concept require bouncing between many small modules?
- Where are modules **shallow**, with an interface nearly as complex as the implementation?
- Where have pure functions been extracted just for testability, but the real bugs hide in how they're called (no **locality**)?
- Where do tightly-coupled modules leak across their seams?
- Which parts of the codebase are untested, or hard to test through their current interface?

Apply the `codebase-design` **deletion test** to anything you suspect is shallow.

### 2. Present candidates as an HTML report

Save the HTML report in the run’s scratch directory, open it in the OpenCode browser when available (`browser.tabs.open({ path })`), and give the user its absolute file path.

Before writing the report, read [HTML-REPORT.md](HTML-REPORT.md): it defines the scaffold, the candidate card with its before/after diagram and recommendation-strength badge, the diagram patterns, and the closing **Top recommendation** section.

**Use GLOSSARY.md vocabulary for the domain, and the `@codebase-design` vocabulary for the architecture.** If `GLOSSARY.md` defines "Order," talk about "the Order intake module," not "the FooBarHandler," and not "the Order service."

**ADR conflicts**: if a candidate contradicts an existing ADR, only surface it when the friction is real enough to warrant revisiting the ADR. Mark it clearly in the card (e.g. a warning callout: _"contradicts ADR-0007, but worth reopening because…"_). Don't list every theoretical refactor an ADR forbids.

Do NOT propose interfaces yet. After the file is written, ask the user: "Which of these would you like to explore?"

### 3. Grilling loop

Once the user picks a candidate, read and follow the `grilling` skill instructions to walk the decision tree with them: constraints, dependencies, the shape of the deepened module, what sits behind the seam, what tests survive.

Side effects happen inline as decisions crystallize; read and follow the `domain-modeling` skill instructions to keep the domain model current as you go:

- **Naming a deepened module after a domain concept not in `GLOSSARY.md`?** Add the term to `GLOSSARY.md` once it is resolved.
- **Sharpening a fuzzy term during the conversation?** Update `GLOSSARY.md` right there.
- **User rejects the candidate with a load-bearing reason?** When the reason meets `domain-modeling`'s ADR criteria and a future explorer would need it, offer an ADR, framed as: _"Want me to record this as an ADR so future architecture reviews don't re-suggest it?"_
- **Want to explore alternative interfaces for the deepened module?** Read and follow the `codebase-design` skill instructions and use its design-it-twice parallel sub-agent pattern.
