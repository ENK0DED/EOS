# Local Markdown issue tracker

Wattwerk specs and tickets live in this checkout. Git ignores `.scratch/`.
Publishing here means writing a local file. Do not post to GitHub.

## Specs and implementation tickets

- Use `.scratch/<feature>/spec.md` for the feature spec.
- Create one file per ticket in `.scratch/<feature>/issues/`, starting
  with `01-<slug>.md`. Keep existing ticket numbers stable.
- To fetch a ticket, open its path or match its number within the feature.
- Put `Status: needs-triage` near the top of a new ticket. Use the values
  in `triage-labels.md`. Append discussion under `## Comments`.
- Keep branch task plans and PR drafts in their existing locations.

## Wayfinding operations

Keep the map in `.scratch/<effort>/map.md` with notes, decisions and
open questions. Give each child a numbered file in `issues/`.

- Record the question and a `Type:` of `research`, `prototype`,
  `grilling` or `task`. Wayfinding uses its own status values.
- Start with `Status: open`. List dependencies as `Blocked by: 01, 02`.
- Pick the lowest-numbered open ticket whose blockers are all resolved.
  Set `Status: claimed` before starting work.
- Append the answer under `## Answer`, set `Status: resolved` and add a
  short decision summary and relative link to the map.
