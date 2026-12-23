# SPDX-License-Identifier: GPL-2.0-only
# Entry points for the proofs. Needs Lean (elan), Python 3 and, for the
# translation check and the mutation test, an unpacked Aeneas release:
#   AENEAS_DIR=/path/to/aeneas make verify
# See specs/aeneas/README.md ("Reproduce") and docs/REFINEMENT_PLAN.md.

.PHONY: verify mutation mutation-quick coverage test-tools

# Every deterministic check of the proofs; stops at the first failure.
# Extra options: make verify ARGS=--keep-going
verify:
	scripts/verify.sh $(ARGS)

# A changed behaviour of bitmap.rs must break a proof (scratch copy; the real
# source is not touched). About 10 minutes; `mutation-quick` is one mutant per function.
mutation:
	python3 scripts/aeneas/mutation_test.py $(ARGS)

mutation-quick:
	python3 scripts/aeneas/mutation_test.py --quick $(ARGS)

# The N3 report, with the verdict on each *_refines theorem.
coverage:
	python3 scripts/aeneas/coverage.py --explain $(ARGS)

# The unit tests of the checking tools only (seconds, no Lean).
test-tools:
	python3 scripts/test_proof_debt.py
	python3 scripts/aeneas/test_coverage.py
	python3 scripts/aeneas/test_mutation.py
