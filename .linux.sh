cd '/mnt/c/Users/bruv-/.t3/worktrees/verimap/t3-efc926c8-5a1b0f97503f049d'
export PLAYWRIGHT_BROWSERS_PATH=/nix/store/h45s5azy1vb1afd0r9m6h1zmgjwx6fhs-playwright-browsers PLAYWRIGHT_SKIP_VALIDATE_HOST_REQUIREMENTS=true
kill 618479
root=$PWD
set -e
git clone -q .base.bundle ~/verimap-check76-efc
cd ~/verimap-check76-efc
tar xf "$root/.walk.tar"
export COVERAGE_BASE=HEAD COVERAGE_REQUIRE_BASE=1 CARGO_BUILD_JOBS=6
nix develop -c bash -c 'for t in fmt gen fmt-check lint test test-wasm check-generated coverage e2e; do just "$t" >$HOME/check76-$t 2>&1; echo "$t $?"; done'