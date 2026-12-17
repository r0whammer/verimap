cd '/mnt/c/Users/bruv-/.t3/worktrees/verimap/t3-efc926c8-5a1b0f97503f049d'
export PLAYWRIGHT_BROWSERS_PATH=/nix/store/h45s5azy1vb1afd0r9m6h1zmgjwx6fhs-playwright-browsers PLAYWRIGHT_SKIP_VALIDATE_HOST_REQUIREMENTS=true
cd ~/verimap-check76-efc/web
export PATH="$(cut -c6- ~/walk76-path)"
set -e
pnpm run build > ~/check76-build 2>&1 || { tail -15 ~/check76-build; exit 1; }
sed 's/const port = 4173/const port = 49776/' playwright.config.ts > .walk76.config.ts
trap 'rm -f .walk76.config.ts' EXIT
verimap-xvfb pnpm exec playwright test -c .walk76.config.ts capture.spec.ts --workers=1 --timeout=90000 > ~/check76-browser 2>&1 || { tail -30 ~/check76-browser; exit 1; }
tail -7 ~/check76-browser