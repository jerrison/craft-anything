# ADR 0001: One fused Study per clone, with provenance per source

Status: Accepted

## Context

A phone app can be learned about three ways: pictures and recordings someone
supplies, watching the real app run, and reading its package file. Each way
sees a different slice. Supplied pictures cannot show screens nobody
photographed. A live session cannot show a screen a traversal never reached.
A package file says what is inside the app, not what any screen looks like.
Picking one way per clone would make the clone's quality depend on which way
the person happened to pick, and switching later would mean re-studying.

## Decision

All available input modes fuse into one Study per clone. Every fact in the
Study carries its provenance — which source it came from — and evidence that
loses a conflict (ADR 0003) is retained with its provenance, not deleted.

## Consequences

Good: one Study shape and one builder brief whatever the inputs; a clone
started from supplied pictures can gain live screens later without starting
over; provenance makes every builder claim checkable against its source.

Bad: fusion and conflict reporting are new, permanent machinery. The Study
format is now a contract that supplied captures, live sessions, and package
studies must all be able to write into, so changing it later touches every
input mode at once.

Alternatives rejected: one input mode per clone (simpler, but quality is
capped by the weakest mode chosen); separate studies merged only in prose in
the builder's brief (no machine-checkable provenance, conflicts hidden).
