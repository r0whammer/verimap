cd '/mnt/c/Users/bruv-/.t3/worktrees/verimap/t3-efc926c8-5a1b0f97503f049d'
export PLAYWRIGHT_BROWSERS_PATH=/nix/store/h45s5azy1vb1afd0r9m6h1zmgjwx6fhs-playwright-browsers PLAYWRIGHT_SKIP_VALIDATE_HOST_REQUIREMENTS=true
nix develop path:. -c bash -c 'for t in gen fmt-check lint test test-wasm check-generated coverage e2e; do just "$t" >/tmp/walk76-$t 2>&1; echo "$t $?"; done'