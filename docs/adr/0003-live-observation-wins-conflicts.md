# ADR 0003: Live observation wins conflicts; losing evidence is kept

Status: Accepted

## Context

Sources disagree. Supplied pictures may predate an app update; a package
file describes the version on disk, which may not be the version anyone
runs; two live sessions can differ when the service behind the app changed.
Fusion (ADR 0001) needs a precedence rule, or every disagreement becomes a
judgement call buried in prose.

## Decision

When observations of the same screen conflict, the live observation wins.
Every conflict is reported with both accounts, and the losing evidence stays
in the Study with its provenance. Precedence is per screen, not per clone:
a live session that never reached a screen does not override a supplied
picture of it.

## Consequences

Good: what a person sees when they open the original today is what the clone
is judged against; retaining losers means a wrong live reading (a loading
spinner photographed as a screen) can be demoted later without re-capturing.

Bad: "live wins" can entrench a transient state (an error page, a skeleton
loading screen) over the settled design in supplied pictures. The retained
losers and the conflict report are the mitigation: the builder sees the
disagreement and the gate compares against the fused screen, so a transient
reading is visible in the report rather than silently canonical.

Alternatives rejected: newest source wins (file dates of supplied pictures
say nothing about the app); package wins (describes bytes, not behaviour);
majority vote (two stale sources would outvote the one live truth).
