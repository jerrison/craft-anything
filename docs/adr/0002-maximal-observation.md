# ADR 0002: Observe maximally — hierarchy, network, and binary study together

Status: Accepted

## Context

A screen picture alone under-determines a clone: the same pixels can come
from different controls, and behaviour (loading, errors, empty states) is
invisible in a still. Conversely, watching an app run shows behaviour but not
screens nobody reaches, and a package study shows bundled screens and strings
the live app may never display.

## Decision

Where tooling allows, a live session observes maximally: the screen picture,
the hierarchy of what is on the screen, and network activity. A package file
is studied with the same binary parsers used for other programs. None of
these replaces the others; they are separate observations in the one Study
(ADR 0001), each with its own provenance.

## Consequences

Good: the Ready gate can compare hierarchy and state, not pixels alone, so a
clone that merely paints a picture of the original fails the gate; network
shape (endpoints, methods) is available to the builder without guessing.

Bad: maximal capture collects more than a picture — including secrets and
personal data that a live session can touch. Raw captures therefore stay on
the person's computer only, are redacted before anything reaches the Study
or the builder, and have a purge path. Tooling gaps (a host that cannot
report its hierarchy) degrade to an honest "could not be compared", never to
a silent pass.

Alternatives rejected: pictures only (cannot gate on hierarchy or state);
live only (unreached screens and bundled assets stay invisible).
