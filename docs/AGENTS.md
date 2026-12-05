# Documentation

| File | Contents | Update when |
| --- | --- | --- |
| [../README.md](../README.md) | User-facing overview, first capture, file formats | A workflow, menu path, or format changes |
| [../MECHANICS.md](../MECHANICS.md) | Recording, rendering, and device protocol notes with measurements | Behavior or a measured number changes |
| [../mechanics.json](../mechanics.json) | Constants with their source | A listed constant changes or a sourced one is added |
| [feature-gaps.md](feature-gaps.md) | Comparison with other analyzers, ranked gaps, implemented milestones | A gap closes: update its area section and the table's Status column, and add a milestone section |
| [protocol-decoder-roadmap.md](protocol-decoder-roadmap.md) | Ranked decoder backlog, Rust library assessment, and implementation choices | Decoder scope, status, or library evidence changes |
| [ui-improvements-roadmap.md](ui-improvements-roadmap.md) | Visual audit findings in numbered areas with acceptance checks | An area is done: add an **Implemented.** paragraph with what changed and how it was verified |
| [dependency-adoption.md](dependency-adoption.md) | Measurements for dependency changes | A dependency is adopted, replaced, or upgraded |
| [index.html](index.html), [site.css](site.css), [site.js](site.js) | GitHub Pages site, served from this folder | See below |

## Pages site

- When `site.css` changes, update its `?v=` query string in `index.html`.
- Screenshots in [screenshots/](screenshots/) are native app renders in WebP.
  Redact device serial numbers.

## Recording measurements

- Give before and after values, the machine, the build profile, the sample
  count, and the command that reproduces the run.
- Say what was measured and what was left out, for example CPU time for
  layout and tessellation versus completed native redraws.
- Separate physical-analyzer results from software replay.

## Writing

- Plain declarative sentences. No narrative about how the work was done.
- Menu paths are written as **File → Save capture…**.
- Link the source file or external reference that supports a claim.
