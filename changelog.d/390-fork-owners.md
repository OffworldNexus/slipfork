### Added

- `slipfork fork <name> --as <identity>` records who may change the files a `CODEOWNERS` file gives an owner. Write each identity as `CODEOWNERS` does: `@user`, `@org/team` or an email. `--as @xowap,@acme/platform` and `--as @xowap --as @acme/platform` store the same list, and case does not matter.
- A fork freezes its `CODEOWNERS` rules, its identities and a baseline when it is created. Editing `CODEOWNERS` in the fork afterwards changes nothing stored for it. Nothing is enforced yet.
- `fork` warns on stderr when an identity owns nothing in `CODEOWNERS`, and when a `CODEOWNERS` line is invalid and skipped.
- `status` shows a fork's identities after its lineage, and `status --json` carries `"identities": []` on every fork, even when the list is empty.
