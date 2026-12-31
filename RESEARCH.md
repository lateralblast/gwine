# Research

Ideas considered but not built, so they are not lost and not re-litigated. Open work belongs in [TODO.md](TODO.md), not here.

## Async (tokio) API

**Idea:** offer an async client, for example behind a `tokio` feature, to match the async Python library.

**Why it might help:** callers that already run an async runtime could poll several inverters without a thread each.

**Decision:** not built. The crate is std-only and blocking by design, with no dependencies, so it builds anywhere and adds nothing to a caller's dependency tree. The inverter requests are sequential per device, and a thread per inverter is enough for the use the crate is for. Revisit if a caller needs many inverters at once.

**Open questions:**

- Would callers poll many inverters at once often enough to justify a runtime dependency?
- Should an async client wrap the blocking one (`spawn_blocking`), rather than duplicate the protocol code?
