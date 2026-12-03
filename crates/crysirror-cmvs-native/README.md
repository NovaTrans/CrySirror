# crysirror-cmvs-native

Mode: `integrated` (native runtime library backing `crysirror-cmvs-integrated`).

This workspace crate maintains the complete CMVS / CVNS native Rust runtime imported from `https://github.com/Shizuku-in/cmvs-rs` at commit `382c9016560bfbc4726ac1d8796e92f7afdefdf9` (`MIT OR Apache-2.0`; see [LICENSE-MIT](LICENSE-MIT), [LICENSE-APACHE](LICENSE-APACHE), and [SOURCE.json](SOURCE.json)).

## Scope and boundaries

- Contains the VM, CPZ1–CPZ7 archive readers, PB2/PB3/JBP1/JBPD/MSK/PS2/PS3/PSS/MGV/CMV/save formats, 26+ engine build profiles, OpenType glyph renderer, pure-Rust Ogg/Vorbis & PCM WAVE pull-mode software mixer, pure-Rust MGV1 Ogg/Theora decoder, offscreen `wgpu` scene compositor (`wgpu-renderer` feature), portable host session helpers, and portable console GPU compositor / controller helpers.
- Owns no OS windows, no `winit` event loop, no OS audio playback devices (`rodio` is compiled with `default-features = false` for pull-mode mixing only), and no CrySirror dependencies.
- All filesystem access flows through `cmvs_core::host::filesystem::HostFs` (including movie audio via `NativeAudio::pull_with_fs`), allowing `crysirror-cmvs-integrated` to bind scoped `ClientStorage` capabilities (local, NFS, SMB) or console filesystem roots.
