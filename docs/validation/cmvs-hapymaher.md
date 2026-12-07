# CMVS Hapymaher RE sample

2026-12-07. The installed *Hapymaher RE* build (`cmvs64.exe`, PE COFF
timestamp `0x6365776c`, 2022-11-05) is the first CPZ5 sample for the
`Pc20221105X64` profile.

| Area | Evidence |
| --- | --- |
| Admission | The built-in profile registry reads the PE stamp and selects `pc-20221105-x64`. The installation's `cmvs.profile.json` supplies the CPZ5 scheme; the 96-byte secret stays in the scoped key provider. |
| Archives | `data/pack/*.cpz` are CPZ5. The shared `purple-software/cpz5-cmvs` reader decrypted `bg.cpz` to 175 entries (`pb3/bg000a.pb3` …) and the VM loaded script, image and audio members through the same scoped registry. |
| Startup | `start.ps3` is a loose PS2A script. The boot reaches the original Purple Software logo, title, load menu and the first story dialogue. |
| Input | No synthetic input is required for the captures below; the profile runs its native idle timeline. |
| Environment | The local Vulkan loader had RivaTuner Statistics Server and OBS capture layers attached; `VK_LOADER_LAYERS_DISABLE=*` was used for the headless runs. This is a local overlay condition, not a player requirement. |
| Regression | The Amatsutsumi 2016 x64 profile still reaches its title at 1150 headless frames. |
| Tests | `cargo test -p crysirror-formats-arc --lib cpz5_cmvs` and `cargo test -p crysirror-cmvs --lib --features runtime` cover checksum, MD5 variants and the CMVS runtime. |

## Captures

Headless `play --headless --no-audio`, 1920×1080 canvas.

![Purple Software logo](https://raw.githubusercontent.com/Project-Shinkirou/CrySirror/validation/hapymaher-screenshots/hapymaher-logo.png)

![Hapymaher RE title](https://raw.githubusercontent.com/Project-Shinkirou/CrySirror/validation/hapymaher-screenshots/hapymaher-title.png)

![Hapymaher RE story opening](https://raw.githubusercontent.com/Project-Shinkirou/CrySirror/validation/hapymaher-screenshots/hapymaher-story.png)

## Remaining

The 2021 dispatch inventory remains the baseline. The `pc-20221105-x64`
profile shares the current upstream CMVS runtime and opcode set. This sample
confirms CPZ5 resource admission and the visual/story path; it does not close
the open 2021 selectors or claim native save interchange.
