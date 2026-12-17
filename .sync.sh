cd '/mnt/c/Users/bruv-/.t3/worktrees/verimap/t3-efc926c8-5a1b0f97503f049d'
export PLAYWRIGHT_BROWSERS_PATH=/nix/store/h45s5azy1vb1afd0r9m6h1zmgjwx6fhs-playwright-browsers PLAYWRIGHT_SKIP_VALIDATE_HOST_REQUIREMENTS=true
dest=$HOME/verimap-check76-efc
cp --parents crates/verimap-wasm/src/session.rs docs/{protocol,status}.md web/src/{App.tsx,map/CesiumMap.ts,session/useSession.ts} "$dest"
cd "$dest"
ls ~/check76*
ps -eo pid,etime,args | grep -E 'for t in fmt|pnpm install' | cut -c1-155
ls -ld web/node_modules
tail ~/check76-fmt