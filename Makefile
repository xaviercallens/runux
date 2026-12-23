# SPDX-License-Identifier: GPL-2.0-only
# Entry points for the proofs. Needs Lean (elan), Python 3 and, for the
# translation check and the mutation test, an unpacked Aeneas release:
#   AENEAS_DIR=/path/to/aeneas make verify
# See specs/aeneas/README.md ("Reproduce") and docs/REFINEMENT_PLAN.md.

.PHONY: verify mutation mutation-quick coverage audit axioms test-tools

# Every deterministic check of the proofs; stops at the first failure.
# Extra options: make verify ARGS=--keep-going
verify:
	scripts/verify.sh $(ARGS)

# A changed behaviour of bitmap.rs must break a refinement proof (scratch copy;
# the real source is not touched). About 10 minutes; `mutation-quick` is one
# mutant per N3 function (about 6 minutes).
mutation:
	python3 scripts/aeneas/mutation_test.py $(ARGS)

mutation-quick:
	python3 scripts/aeneas/mutation_test.py --quick $(ARGS)

# The N3 report, with the verdict of Lean (KcoreAudit.lean) on each *_refines theorem.
coverage:
	python3 scripts/aeneas/coverage.py --explain $(ARGS)

# lake build, then the checks of KcoreAudit.lean on the elaborated proofs
# (target/aeneas/audit.json): axioms of every theorem, N3 verdicts.
audit:
	python3 scripts/aeneas/audit.py $(ARGS)

# Rewrite specs/aeneas/AXIOMS.txt and specs/lean4/AXIOMS.txt after a change of theorems.
axioms:
	scripts/aeneas/check_axioms.sh $(ARGS)

# The unit tests of the checking tools only (seconds, no Lean).
test-tools:
	python3 scripts/test_proof_debt.py
	python3 scripts/aeneas/test_audit.py
	python3 scripts/aeneas/test_coverage.py
	python3 scripts/aeneas/test_mutation.py
