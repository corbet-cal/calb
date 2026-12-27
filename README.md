# calb

<!-- ccid:security:begin (rendered by ccid render; do not edit by hand) -->
**Security and dependencies:** watched by Renovate (with OSV vulnerability alerts); an update is merged only when its tests pass. See the [security policy](SECURITY.md).
<!-- ccid:security:end -->

Calendar booking tool of the calendar family. It makes a [calrs](https://cal.rs) booking page hold exactly a declaration.

calrs keeps its booking types, weekly hours, booking questions and the host's page profile in its own SQLite database; its command line sets only a few of them and there is
no API for the rest. `calb` writes a declaration into that database in one immediate transaction, so the booking page is declared, not hand-kept.

```
calb check --db calrs.db --declaration cal.json --set-file NAME=PATH ...   # list the drift, change nothing (exit 3 when there is drift)
calb apply --db calrs.db --declaration cal.json --set-file NAME=PATH ...   # write it; run while calrs is idle
```

* Idempotent: a second `apply` changes nothing; every difference is printed (`drift:` or `changed:`).
* It never creates a user and never removes a whole type. Types and booking questions the declaration does not name are only reported (`notice:`); `--prune` removes undeclared questions inside declared types.
* `@NAME@` placeholders in the declaration are filled from `--set-file NAME=PATH` (first line of a file) or the variable `CALB_NAME`; an unfilled one is an error, so a placeholder can never reach a public page. Values never go into the command line.
* Several lengths: an entry lists `lengths`; the first keeps the slug, each other length becomes its own type `<slug><minutes>`, linked from the default page and listed under an extra section. When calrs can offer a length choice on one page, only this expansion changes, not the declaration.
* Small print: calrs has no page footer, so the declared block is appended as the last paragraph of every type's description, which is shown on the page where a guest picks a time.

The declaration is JSON; its shape is `src/lib.rs` (`Declaration`) and `tests/declaration.json` is a complete example. The private values of a deployment live outside this repository.

## Tests

* `cargo test`: apply, apply again (no change), change one value (one change), lengths, placeholders, undeclared items.
* `tests/real.sh CALRS_BINARY CALB_BINARY DECLARATION` with `CALRS_SRC` set: the same against a real calrs with an empty database, and the pages read back over HTTP.

Licence: `LGPL-3.0-only WITH LGPL-3.0-linking-exception`; see `LICENSE`.
