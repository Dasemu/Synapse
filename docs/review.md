# Review: flashcards and resurfacing

The **Review** view holds the cards due today and two lists of notes worth another look. A
collapsible summary also appears on today's journal when there is something to show.

## Cards

- A block tagged `#card` with children: the block is the question, the children the answer.
  A card without children is not reviewed (there is nothing to show yet).
- A block with `{{cloze text}}` (no tag needed): the text is hidden until the answer. All the
  clozes of a block are hidden together, as one card.

`/card` and `/cloze` insert them. Blocks of templates are skipped.

In a session, space or Enter shows the answer and `1`-`4` grade it (again, hard, good, easy).
"Again" keeps the card due and moves it to the end of the session.

## Scheduling

SM-2 (`synapse-core::review::sm2`): ease starts at 2.5, never below 1.3, and changes by the SM-2
formula with qualities 1, 3, 4 and 5. Intervals in days:

| Successful reviews so far | Hard | Good | Easy |
|---|---|---|---|
| 0 | 1 | 1 | 4 |
| 1 | 3 | 6 | 8 |
| 2 or more | × 1.2 | × ease | × ease × 1.3 |

"Again" resets the count and leaves the card due today.

## Where the state lives

In the graph's module data store (`module_data`) under the reserved id `synapse.review`, one
entry per card (`card/<block id>`) and per dismissal (`dismiss/<page id>`). No module can be
installed with that id. This choice, over block properties:

- syncs through the op log like any module data, last writer wins per card;
- does not rewrite the block, so answering never conflicts with text edits on another device;
- leaves `updated_at`, the activity trail and the note text untouched.

## Resurfacing

- **On this day**: written journals with today's day of the month in earlier months and years,
  anniversaries first (up to 5).
- **Forgotten but connected**: notes with no visit or edit for 30 days whose strength (pages
  linking to them plus stored synapse weights) is at least 2, ranked by strength and age (up
  to 5). A visit is the last time one of the note's synapses fired (navigating to or from it,
  or linking it).

Dismissing hides a journal for the rest of the day and a note for 90 days.

## Known limits

- Deleting a card's block leaves its schedule entry behind (harmless).
- A block has one schedule, however many clozes it has.
- The automatic history snapshots do not include review state.
