# The lexicon of modal words

This file is the reference for the modal words that review-tool reads in a governance document, and for the rules that turn a change of those words into a class. The code is in `crates/review-core/src/model/lexicon.rs`. Tests compare this file with the code, so the two cannot drift. The design is in ADR 0032 and in spike C (`docs/superpowers/spikes/2026-12-27-m3-c-lexicon.md`).

Lexicon version: 2. The hash of the table is in the source as `LEXICON_HASH`. Changing a row, a scope list, a mask rule or a matching rule needs a new version.

## The table

An entry has an id, the text it matches, a case rule, a polarity, a force name and a confidence. `caps` means the entry matches its exact upper-case text only. `any` means it ignores ASCII case. Two entries, `lc.never` and `lc.always`, have a second confidence for the form written fully in capitals. The other entries have the same value in both columns.

<!-- lexicon:table:start -->
| id | text | case rule | polarity | force name | confidence_milli | caps confidence_milli |
|---|---|---|---|---|---|---|
| `caps.must_not` | `MUST NOT` | caps | neg | mandatory | 1000 | 1000 |
| `caps.shall_not` | `SHALL NOT` | caps | neg | mandatory | 1000 | 1000 |
| `caps.must` | `MUST` | caps | pos | mandatory | 1000 | 1000 |
| `caps.shall` | `SHALL` | caps | pos | mandatory | 1000 | 1000 |
| `caps.required` | `REQUIRED` | caps | pos | mandatory | 600 | 600 |
| `caps.should_not` | `SHOULD NOT` | caps | neg | recommended | 1000 | 1000 |
| `caps.not_recommended` | `NOT RECOMMENDED` | caps | neg | recommended | 1000 | 1000 |
| `caps.should` | `SHOULD` | caps | pos | recommended | 1000 | 1000 |
| `caps.recommended` | `RECOMMENDED` | caps | pos | recommended | 800 | 800 |
| `caps.may` | `MAY` | caps | pos | permitted | 1000 | 1000 |
| `caps.optional` | `OPTIONAL` | caps | pos | permitted | 600 | 600 |
| `lc.shall_not` | `shall not` | any | neg | mandatory | 900 | 900 |
| `lc.shall` | `shall` | any | pos | mandatory | 900 | 900 |
| `lc.never` | `never` | any | neg | mandatory | 800 | 950 |
| `lc.do_not` | `do not` | any | neg | mandatory | 800 | 800 |
| `lc.dont` | `don't` | any | neg | mandatory | 800 | 800 |
| `lc.always` | `always` | any | pos | mandatory | 700 | 950 |
| `lc.must_not` | `must not` | any | neg | mandatory | 600 | 600 |
| `lc.mustnt` | `mustn't` | any | neg | mandatory | 600 | 600 |
| `lc.must` | `must` | any | pos | mandatory | 600 | 600 |
| `ext.should_not` | `should not` | any | neg | recommended | 500 | 500 |
| `ext.shouldnt` | `shouldn't` | any | neg | recommended | 500 | 500 |
| `ext.should` | `should` | any | pos | recommended | 500 | 500 |
<!-- lexicon:table:end -->

The text `don't` is matched with an ASCII apostrophe and with U+2019. The same holds for `mustn't` and `shouldn't`.

Two entries are not plain words. `caps.may` skips a month (see below). `caps.required`, `caps.recommended` and `caps.optional` exist only in capitals, because the lower-case words are common prose.

## Force

Force is the order of the scale: mandatory (3) above recommended (2) above permitted (1) above no modal (0). This is the split of RFC 2119. `MUST`, `MUST NOT`, `SHALL`, `SHALL NOT` and `REQUIRED` are absolute. `SHOULD`, `SHOULD NOT` and `RECOMMENDED` allow exceptions. `MAY` and `OPTIONAL` are optional. A prohibition and an obligation of the same force have the same level. A change of polarity at the same force is a flip, not a step on the scale. `never` and `always` are placed at mandatory by assumption.

## How a word is matched

- A match is a whole word. No ASCII letter, digit, `_` or `-` may touch it, before or after. So `must-have`, `do-not-use`, `never-ending` and `must_not` match nothing. A letter outside ASCII does not stop a match, so `must` inside `日本must語` matches. That is a known gap (#181).
- At one place the longest form wins. `MUST NOT` is one match, not `MUST`. Of two matches of the same length, the capital entry wins.
- A two-word form (`MUST NOT`, `do not`, `NOT RECOMMENDED`) joins across a gap of one to three units. A unit is one space, tab, `*` or `_`, or one line break with the prefix of its container that follows it. A line break is `\n`, `\r\n` or a lone `\r`. Its prefix is any run of spaces, tabs and `>`, so a quote marker or the indent of a list item adds no unit. The first byte of the gap is not `_`. A gap has at most one line break: a blank line ends the form. Four units do not join, so `MUST    NOT` and `MUST   \nNOT` are `MUST`, while `MUST\n> NOT`, `MUST\n   NOT` and `MUST  \nNOT` are `MUST NOT`. A file with CRLF line ends reads the same as one with LF. Unicode white space is not a gap (#181).
- `NEVER` and `ALWAYS` written fully in capitals get confidence 950. `Never`, `never`, `Always` and `always` get the lower value of the table.
- `MAY` followed after spaces by a four-digit year, or by digits and an ordinal suffix (`st`, `nd`, `rd`, `th`), is a month and matches nothing. `Version 0 MAY use it` is a modal.
- `MAY NOT` matches nothing at all, neither `MAY` nor `NOT`. RFC 2119 does not define it. The same holds for `MAY not` and for any gap, as defined above, between the two words, including a line break and its prefix.
- A modal that is the whole quoted token is a mention and is skipped: `"always"`, `“never”`, `"must not"`. Other quoted text is kept, so `"never run"` is found. Only the double quote and the curly double quotes count.

## What is masked

Before the words are read, these bytes are blanked. The text keeps its length, so every byte range stays valid.

- Code spans, with the pairing of the sentence splitter.
- Link destinations, from `](` to the matching `)`, with nesting.
- Bare URLs: `http://`, `https://` and `ftp://`, up to the next white space.
- Inline HTML tags and autolinks: `<` and an ASCII letter, `/`, `!` or `?`, up to the next `>`.

An opener with no closer masks nothing. Once a search for a closer has run to the end of the text, the scan does not search again, so the work stays linear. For a link destination that is a known gap: the search tracks nested parentheses, so in `](a [x](never.md) b` the first search fails and the later `](never.md)` is not masked (#185). Link text is not masked. Table cells are read.

Clause kinds that are read: heading, paragraph, table row. Code blocks, HTML blocks, link definitions and front matter have no wording.

## What is not in the lexicon

These are left out on purpose. Counts are from spike C, over seven repositories.

- `may` in lower case (154 prose hits). About one in three is a permission and the rest is possibility. Write `MAY NOT` or `MUST NOT` in a rule file. Note that `MAY NOT` is itself not read.
- `MAY NOT` (see above).
- The hyphen forms, such as `must-have` and `do-not-use`.
- `can` (457) and `cannot` or `can't` (150).
- `only` (713). It is a scope word, not a modal.
- `need to`, `has to` and `have to` (66).
- `ensure` (32), `avoid` (31) and lower-case `required` (29).
- `forbidden` and `prohibited` (1).
- Underscore emphasis such as `_must_`, because `_` touches the word.

## Scope words

Two lists feed the rules that say a rule was rescoped. They are compared as multisets of lower-case whole words in the masked text.

<!-- lexicon:scope:start -->
condition: if when whenever unless except only otherwise provided until without
quantifier: all any each every some no none both either neither
<!-- lexicon:scope:end -->

## Rules and classes

A rule has two spellings: the id of spike C and the name in the JSON. A class is one of six words. A node can hold several classes, because one paragraph holds many sentences.

| spike C id | JSON name | class | fires when |
|---|---|---|---|
| `G-ADD` | `add` | `added` | a clause has a modal word and has no partner on the other side |
| `G-REM` | `remove` | `removed` | the same, the other way |
| `G-UP` | `up` | `strengthened` | a pair has the same number of modals, and an aligned modal (in byte order) has a higher force on the head side |
| `G-DOWN` | `down` | `weakened` | the same, with a lower force |
| `G-UP-MAX` | `up_max` | `strengthened` | the counts differ, and the highest force is higher on the head side |
| `G-DOWN-MAX` | `down_max` | `weakened` | the counts differ, and the highest force is lower on the head side |
| `G-ADD-MODAL` | `add_modal` | `added` | the counts differ, the highest force is equal, and the head side has more modals |
| `G-REM-MODAL` | `remove_modal` | `removed` | the same, with fewer modals on the head side |
| `G-FLIP` | `flip` | `reversed` | the same count, the same force and a different polarity (`MUST` to `MUST NOT`, `never` to `always`) |
| `G-SCOPE-COND` | `scope_condition` | `rescoped` | both sides have a modal, no modal rule fired, and the condition words differ |
| `G-SCOPE-QUANT` | `scope_quantifier` | `rescoped` | the same, and the quantifier words differ |
| `G-SCOPE-REF` | `scope_reference` | `rescoped` | the same, and the text inside a code span on one side is not a substring of the whole text of the other side, in ASCII lower case, with nothing masked (#186) |

## What a class does not mean

A class says where a modal word moved on the scale above. `weakened` means the modal word moved down the lexicon scale. `strengthened` means it moved up. `reversed` means the polarity changed at equal force. `rescoped` means a scope word or a code span changed while the modals stayed. No class judges the edit. No word of the lexicon or of a class says that a change helps or harms. Wording that can read as a verdict is never used in an id, a rule name or this file, and a test checks it.

A class is a pointer for a reviewer, not a finding. The modal words and the scope words that decided it are shown with it.

## Confidence

The confidence numbers are uncalibrated guesses, ordered by reading. They come from reading samples of real documents. They do not come from a measured error rate. For example `lc.always` and `lc.never` are often descriptive in user documents, and about half of the lower-case `should` hits are expected behaviour, not a recommendation. The confidence of a node is the lowest confidence among its modals and those of its partner. A calibration needs a labelled corpus, which does not exist yet.
