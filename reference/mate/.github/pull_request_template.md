# Which issue or RFC does this PR close?

<!--
Link the related issue or RFC using GitHub syntax.
For example, `Closes #123` closes issue #123.
If this PR implements an RFC, link the RFC and any tracking issue.
Substantial features need an RFC under docs/rfcs before implementation.
-->

Closes #

# Rationale for this change

<!-- Explain why this change is needed. A short summary is enough if the linked issue or RFC already explains it. -->

# What changes are included in this PR?

<!-- Summarize behavior, API, docs, and test changes. -->

# Are there any user-facing changes?

<!-- Call out user-facing changes and breaking changes to public APIs or persisted formats explicitly. Update docs/README.md and the relevant RFC when needed. -->

# Design contract check

<!-- For changes touching execution, permissions, state, or tools. Delete if not applicable. -->

- [ ] Run mode declared (personal interactive / unattended / attended); approval policy is not inferred from deployment location.
- [ ] Authority owner of each fact is explicit; old execution fencing and Workspace cleanup are handled.
- [ ] External writes go through the application Controller; `unknown` results are reconciled, never blindly retried.
- [ ] Permission enforcement point and bypass paths are stated; no credentials or sensitive content in logs/events.

# How was this change tested?

<!--
List commands run, tests added or updated, and manual validation.
State the pinned Codex version and controlled CODEX_HOME when execution behavior is involved.
Distinguish real runs from mocks or scripted fixtures.
-->

# AI usage statement

<!-- If AI tools were used to build this PR, describe the tool and model where possible. Otherwise write `Not used`. -->
