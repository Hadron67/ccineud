# Issue tracker: Local Markdown

Issues and specs for this repo live as markdown files in `.scratch/`. This is the default for local development: no remote, no tracker account, and no CLI are needed.

## Conventions

- One feature per directory: `.scratch/<feature-slug>/`
- The spec is `.scratch/<feature-slug>/spec.md`
- Implementation issues are one file per ticket at `.scratch/<feature-slug>/issues/<NN>-<slug>.md`, numbered from `01`, never a single combined tickets file
- The ticket number is the `NN` prefix (`01`, `02`, ...)
- Triage state is recorded as a `Status:` line near the top of each issue file (see `triage-labels.md` for the role strings)
- Triage category is recorded as a `Category:` line near the top of each issue file (`bug` or `enhancement`)
- Comments and conversation history append to the bottom of the file under a `## Comments` heading
- Wayfinding tickets record `Type:` (`research`/`prototype`/`grilling`/`task`), `Status:` (`open`, `claimed`, or `resolved`), and `Blocked by:` near the top

## When a skill says "publish to the issue tracker"

Create the file the skill asked for, creating directories as needed:

- **Publish a spec** → write `.scratch/<feature-slug>/spec.md`.
- **Publish tickets** → write one file per ticket at `.scratch/<feature-slug>/issues/<NN>-<slug>.md`.

Never combine everything into a single file.

## When a skill says "fetch the relevant ticket"

Read the file at the referenced path. The user may pass the path directly or a ticket number such as `03`; resolve a bare number by matching `.scratch/<feature-slug>/issues/03-*.md` (ask if more than one feature matches). If the user passes a spec path, read it the same way.

## When a skill says "apply a triage role" or "close a ticket"

Edit the `Status:` line in place (and set `Category:` when the skill assigns one). Append triage notes, comments, and agent briefs to the bottom of the file under `## Comments`, starting with the AI disclaimer the skill requires. To close a ticket, set `Status: wontfix` (or the terminal state the skill names) and leave the file in place; never delete it.

## Wayfinding operations

Used by `/wayfinder`. The **map** is a file with one **child** file per ticket.

- **Map**: `.scratch/<effort>/map.md` (the Notes / Decisions-so-far / Fog body).
- **Child ticket**: `.scratch/<effort>/issues/NN-<slug>.md`, numbered from `01`, with the question in the body. A `Type:` line records the ticket type (`research`/`prototype`/`grilling`/`task`); a `Status:` line records `open`/`claimed`/`resolved`.
- **Blocking**: a `Blocked by: NN, NN` line near the top. A ticket is unblocked when every file it lists is `resolved`.
- **Frontier**: scan `.scratch/<effort>/issues/` for files that are open, unblocked, and unclaimed; first by number wins.
- **Claim**: set `Status: claimed` and save before any work.
- **Resolve**: append the answer under an `## Answer` heading, set `Status: resolved`, then add a context pointer (gist + link) under the `## Decisions so far` heading in `map.md`.
