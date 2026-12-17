cd '/mnt/c/Users/bruv-/.t3/worktrees/verimap/t3-efc926c8-5a1b0f97503f049d'
export PLAYWRIGHT_BROWSERS_PATH=/nix/store/h45s5azy1vb1afd0r9m6h1zmgjwx6fhs-playwright-browsers PLAYWRIGHT_SKIP_VALIDATE_HOST_REQUIREMENTS=true
root=$PWD
cd ~/verimap-check76-efc
export PATH="$(cut -c6- ~/walk76-path)" CARGO_BUILD_JOBS=2
grep -inE 'failed|within|error|worker|timed out' web/test-results/*/error-context.md | head -14; tail -4 ~/check76-e2e; ls ~/check76-final*; sed -n '119,147p' web/src/components/Timeline.tsx