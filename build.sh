cargo build --release --target aarch64-apple-darwin
cargo build --release --target x86_64-pc-windows-gnu
cargo clear
cd /Users/chengqiong/Documents/dev/paste2typing_rust && git tag -a v1.0.0 -m "v1.0.0 首个正式版本" && git push origin v1.0.0 2>&1 | tail -4 && git ls-remote --tags origin