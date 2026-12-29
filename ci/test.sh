#!/usr/bin/env bash
# Format, lints, every test, then the line coverage floor: the higher of 70 and ci/coverage-floor.
# CI is to test new and changed lines and what depends on them; this crate's whole test set runs in under a minute, so all of it runs.
# Needs: git, rust (with cargo fmt and clippy), cargo-llvm-cov and llvm; bash and jq for the tests
# that run the steps of the fork's workflow.
set -u
cd "$(dirname "$0")/.." || exit 1
export CARGO_BUILD_JOBS=2 # the runner is a laptop
# a distribution's rust has no llvm tools of its own: take the system's
libdir=$(rustc --print target-libdir)
if [ ! -x "${libdir%/lib}/bin/llvm-profdata" ]; then
  export LLVM_COV="${LLVM_COV:-$(command -v llvm-cov)}"
  export LLVM_PROFDATA="${LLVM_PROFDATA:-$(command -v llvm-profdata)}"
fi

summary=()
failed=0
passed() { summary+=("$1: passed${2:+ ($2)}"); }
failure() {
  summary+=("$1: FAILED${2:+ ($2)}")
  failed=1
}
step() {
  local name=$1
  shift
  echo "=== $name: $*"
  if "$@"; then passed "$name"; else failure "$name"; fi
}

step format cargo fmt --check
step clippy cargo clippy -j2 --locked --all-targets -- -D warnings
step tests eval 'cargo llvm-cov clean --workspace && cargo llvm-cov --no-report -j2 --locked'

echo "=== coverage"
# coverage of a failed run says nothing
if [[ ${summary[-1]} != "tests: passed" ]]; then
  failure coverage "not measured: the tests did not pass"
elif ! cargo llvm-cov report --summary-only || ! json=$(cargo llvm-cov report --json --summary-only); then
  failure coverage "no report"
else
  lines=${json##*\"totals\":}
  lines=${lines#*\"lines\":\{}
  lines=${lines%%\}*}
  [[ $lines =~ \"count\":([0-9]+) ]] && count=${BASH_REMATCH[1]}
  [[ $lines =~ \"covered\":([0-9]+) ]] && covered=${BASH_REMATCH[1]}
  file=$(cat ci/coverage-floor 2>/dev/null)
  if ((${count:-0} == 0)) || [ -z "${covered:-}" ]; then
    failure coverage "cannot read the line totals from the report"
  elif [[ ! $file =~ ^[0-9]{1,3}$ ]] || ((10#$file > 100)); then
    failure coverage "ci/coverage-floor must hold one whole percent, not '$file'"
  else
    file=$((10#$file))
    floor=$((file > 70 ? file : 70))
    whole=$((covered * 100 / count))
    hundredths=$((covered * 10000 / count))
    measured=$(printf '%d.%02d' $((hundredths / 100)) $((hundredths % 100)))
    numbers="lines $measured% ($covered of $count), floor $floor%"
    if ((whole < floor)); then
      failure coverage "$numbers"
    else
      passed coverage "$numbers"
      if ((whole > file)); then
        summary+=("coverage is above ci/coverage-floor ($file): raise it and commit: echo $whole > ci/coverage-floor")
      fi
    fi
  fi
fi

echo "=== summary"
printf '%s\n' "${summary[@]}"
exit "$failed"
