cd '/mnt/c/Users/bruv-/.t3/worktrees/verimap/t3-efc926c8-5a1b0f97503f049d'
export PLAYWRIGHT_BROWSERS_PATH=/nix/store/h45s5azy1vb1afd0r9m6h1zmgjwx6fhs-playwright-browsers PLAYWRIGHT_SKIP_VALIDATE_HOST_REQUIREMENTS=true
cd ~/verimap-check76-efc
export COVERAGE_BASE=HEAD COVERAGE_REQUIRE_BASE=1 CARGO_BUILD_JOBS=2
nix develop -c bash -c 'for t in coverage lint test test-wasm check-generated; do just "$t" >$HOME/check76-final-$t 2>&1; echo "$t $?"; done'