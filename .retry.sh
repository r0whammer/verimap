cd '/mnt/c/Users/bruv-/.t3/worktrees/verimap/t3-efc926c8-5a1b0f97503f049d'
export PLAYWRIGHT_BROWSERS_PATH=/nix/store/h45s5azy1vb1afd0r9m6h1zmgjwx6fhs-playwright-browsers PLAYWRIGHT_SKIP_VALIDATE_HOST_REQUIREMENTS=true
cd ~/verimap-check76-efc
export PATH="$(cut -c6- ~/walk76-path)" CARGO_BUILD_JOBS=3
while test -e web/.walk76.config.ts; do sleep 3; done
just lint > ~/check76-relint 2>&1; echo "lint $?"
just fmt-check > ~/check76-refmt 2>&1; echo "fmt $?"
cd web
pnpm run build > ~/check76-rebuild 2>&1 || { tail -10 ~/check76-rebuild; exit 1; }
sed 's/const port = 4173/const port = 49776/' playwright.config.ts > .walk76.config.ts
trap 'rm -f .walk76.config.ts' EXIT
verimap-xvfb pnpm exec playwright test -c .walk76.config.ts capture.spec.ts --workers=1 > ~/check76-rebrowser 2>&1; tail -12 ~/check76-rebrowser