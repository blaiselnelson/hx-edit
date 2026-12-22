# Vendored code

`hx-proto`, `hx-catalog` and `hx-usb` are copied from
[TonePush](https://github.com/crmne/tonepush) by Carmine Paolino, commit
`94222ffdb8238affef9a73e505f7edc5644892f2`, under the MIT licence in
[LICENSE-tonepush](LICENSE-tonepush).

They are copied rather than linked so this project still builds if the
upstream repository ever goes away. Fixes belong upstream first.

Local change: `hx-usb/tests/device.rs` and `hx-usb/tests/generate_fixtures.rs`
are left out. They write to a connected pedal.

The remaining ignored test in `hx-usb/tests/replay.rs` also writes to a pedal.
Don't run `cargo test -- --ignored` with one connected.
