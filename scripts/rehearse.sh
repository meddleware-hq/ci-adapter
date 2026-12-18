#!/usr/bin/env bash
# rehearse.sh: run the adapter's cluster mode against a real cluster, end to end (FU-0253).
#
#   bash scripts/rehearse.sh <ci-adapter binary built with --features cluster> <image with sh and tar, as registry/path@sha256:...>
#
# Needs `kubectl` and `git` on the machine it runs on, a kubeconfig (or a pod's ServiceAccount) that may create Jobs in `ci-jobs`, and the namespaces of
# `post-bootstrap/_prepared/ci` in the workspace repository. It builds a throw-away Radicle storage with one repository, then runs the adapter the way the broker does
# (one request line on standard input) for two commits: one whose job succeeds and one whose job fails. It checks what the broker would read, that the job really saw the
# commit's files (the source arrives through `pods/attach`, never over the network), that the log was kept, that nothing but the broker's two lines reached standard output,
# and that the pod ran with no ServiceAccount token. The Jobs are deleted at the end. Exit status 0 only when every check passed.
# Stop at the first unexpected failure and treat an unset variable as a mistake; the checks themselves count passes and failures instead of exiting.
set -euo pipefail

bin=${1:?usage: rehearse.sh <ci-adapter binary> <image@sha256:digest>}
image=${2:?usage: rehearse.sh <ci-adapter binary> <image@sha256:digest>}
ns=${REHEARSE_NAMESPACE:-ci-jobs}
work=$(mktemp -d)
pass=0
fail=0
# ok <message>: count and print a passing check.
ok() { pass=$((pass + 1)); echo "  ok   $*"; }
# bad <message>: count and print a failing check.
bad() { fail=$((fail + 1)); echo "  FAIL $*"; }
# The Jobs this run made (named from the two commits, so no other run's Job is touched) are removed whatever happens, and so is the scratch directory.
good=""
bad_commit=""
# cleanup: delete only the two Jobs this run named (a repeat run or another commit is untouched) and the scratch directory, whatever the exit status.
cleanup() {
  for c in "${good}" "${bad_commit}"; do
    [[ -n "${c}" ]] && kubectl -n "${ns}" delete job "ci-${c:0:10}-check" --ignore-not-found --wait=false >/dev/null 2>&1
  done
  rm -rf "${work}"
}
# Run the cleanup on every way out (success, a failed check, an interrupt), so no run leaves its Jobs or scratch files behind.
trap cleanup EXIT

# --- a Radicle storage with one repository: <home>/storage/<id> is a bare git repository -------------------------------------------------------------------------
rid_id=z3rehearsalfixture
home="${work}/home"
mkdir -p "${home}/storage" "${work}/src/.radicle"
# g <args>: git with a fixed identity and branch name, so the fixture commits do not depend on the machine's git configuration.
g() { git -c user.name=t -c user.email=t@example.test -c init.defaultBranch=main "$@"; }
(
  cd "${work}/src"
  g init -q .
  echo "hello from the commit" > hello.txt
  # The first commit's job reads the file and the identity it runs as, and proves it has no token and no route to the API.
  # Each line is a single-quoted YAML scalar (a plain one may not hold ": "); the quoted heredoc keeps the shell from expanding the job's own `$(...)`.
  cat > .radicle/ci.yaml <<'YAML'
jobs:
  - name: check
    image: IMAGE
    resources: small
    run:
      - 'test "$(cat hello.txt)" = "hello from the commit"'
      - 'echo "files: $(ls | tr "\n" " ")"'
      - 'test ! -e /var/run/secrets/kubernetes.io/serviceaccount/token'
      - 'echo "no token"'
YAML
  sed -i "s|IMAGE|${image}|" .radicle/ci.yaml
  g add -A && g commit -q -m good
  git rev-parse HEAD > "${work}/good"
  # The second commit's job fails on purpose.
  sed -i 's|test "$(cat hello.txt)" = "hello from the commit"|test -e does-not-exist|' .radicle/ci.yaml
  g add -A && g commit -q -m bad
  git rev-parse HEAD > "${work}/bad"
)
g clone -q --bare "${work}/src" "${home}/storage/${rid_id}"
good=$(cat "${work}/good")
bad_commit=$(cat "${work}/bad")

cat > "${work}/config.yaml" <<YAML
allowed_images: ["${image}"]
radicle_home: "${home}"
log_dir: "${work}/logs"
info_base_url: "https://source.example/ci"
jobs_namespace: "${ns}"
YAML

# run_adapter <commit>: the adapter as the broker starts it; prints the exit status and leaves standard output and error in files.
run_adapter() {
  local commit=$1
  printf '{"request":"trigger","version":1,"event_type":"push","repository":{"id":"rad:%s","name":"demo","default_branch":"main","private":false,"delegates":["did:key:z6MkDelegate"]},"pusher":{"id":"did:key:z6MkDelegate"},"after":"%s","branch":"main"}\n' "${rid_id}" "${commit}" > "${work}/request"
  CI_ADAPTER_CONFIG="${work}/config.yaml" "${bin}" < "${work}/request" > "${work}/out.${commit:0:7}" 2> "${work}/err.${commit:0:7}" || return 1
}

echo "== a commit whose job succeeds"
run_adapter "${good}" && ok "the adapter exits 0" || bad "the adapter exited non-zero"
out="${work}/out.${good:0:7}"
[[ "$(wc -l < "${out}")" == 2 ]] && ok "exactly two lines for the broker" || bad "standard output has $(wc -l < "${out}") lines"
grep -q '"response":"triggered"' "${out}" && grep -q "\"id\":\"ci-${good:0:10}\"" "${out}" && ok "triggered, with the run id" || bad "no triggered line with the run id"
grep -q '"info_url":"https://source.example/ci/ci-' "${out}" && ok "the report page address is given" || bad "no info_url"
grep -q '"result":"success"' "${out}" && ok "finished: success" || { bad "not a success"; sed 's/^/       err: /' "${work}/err.${good:0:7}" | head -10; }
log="${work}/logs/ci-${good:0:10}-check.log"
[[ -f "${log}" ]] && ok "the log was kept" || bad "no log file"
grep -q "files: .*hello.txt" "${log}" 2>/dev/null && ok "the job saw the commit's files (delivered over attach)" || bad "the job did not see the files"
grep -q "no token" "${log}" 2>/dev/null && ok "the pod had no ServiceAccount token" || bad "token check missing"

echo "== a commit whose job fails"
run_adapter "${bad_commit}" && ok "the adapter exits 0 for a failed run" || bad "the adapter exited non-zero"
out="${work}/out.${bad_commit:0:7}"
[[ "$(wc -l < "${out}")" == 2 ]] && ok "exactly two lines for the broker" || bad "standard output has $(wc -l < "${out}") lines"
grep -q '"result":"failure"' "${out}" && ok "finished: failure" || bad "not a failure"

echo "== the same commit again while its Job still exists"
run_adapter "${good}" && ok "the adapter exits 0" || bad "the adapter exited non-zero"
grep -q '"result":"failure"' "${work}/out.${good:0:7}" && grep -q "already exists" "${work}/err.${good:0:7}" && ok "refused, naming the clash, without touching the first Job" || bad "a second run was not refused"

echo "== what is left on the cluster"
left=$(kubectl -n "${ns}" get job "ci-${good:0:10}-check" "ci-${bad_commit:0:10}-check" -o name 2>/dev/null | wc -l)
[[ "${left}" == 2 ]] && ok "both Jobs remain until their time-to-live (the clash replaced neither)" || bad "${left} of the two Jobs on the cluster"

echo "${pass} passed, ${fail} failed"
[[ ${fail} -eq 0 ]]
