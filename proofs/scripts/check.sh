#!/usr/bin/env bash
# Builds the proofs and checks what they rest on. Run from anywhere: `bash proofs/scripts/check.sh`.
#
# Fails when `lake build` fails, when a headline theorem of scripts/axioms.lean depends on an axiom other than
# `propext` and `Quot.sound` (a proof that used `sorry` depends on `sorryAx`), or when a source file contains `sorry`.
set -euo pipefail

cd "$(dirname "$0")/.."

lake build

if grep -rnE '\bsorry\b' ErdenProofs ErdenProofs.lean; then
    echo 'check: a proof source contains sorry' >&2
    exit 1
fi

axioms="$(lake env lean scripts/axioms.lean)"
printf '%s\n' "$axioms"

expected="$(grep -c '^#print axioms ' scripts/axioms.lean)"
reported="$(printf '%s\n' "$axioms" | grep -c "^'Erden\.")" || true
if [ "$reported" -ne "$expected" ]; then
    echo "check: expected an axiom report for $expected theorems, got $reported" >&2
    exit 1
fi

# Join each report onto one line (a long axiom list wraps), then keep the reports that name any other axiom.
unexpected="$(
    printf '%s\n' "$axioms" |
        awk '/^'"'"'Erden\./ { if (line != "") print line; line = $0; next } { line = line " " $0 } END { if (line != "") print line }' |
        grep -vE "(does not depend on any axioms|depends on axioms: \[(propext|Quot\.sound)(, (propext|Quot\.sound))*\])$" || true
)"
if [ -n "$unexpected" ]; then
    echo 'check: a theorem depends on an axiom other than propext and Quot.sound:' >&2
    printf '%s\n' "$unexpected" >&2
    exit 1
fi

echo "check: $reported theorems, no sorry, axioms within propext and Quot.sound"
