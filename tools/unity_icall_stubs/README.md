# Unity constant internal-call table

Regenerates `crates/crysirror-unity/src/native/bind/player_stubs/rows.rs`:
the internal calls whose Windows player implementation returns a constant.
Inputs are local analyses of the user's own player binaries; nothing from
them is committed except the resulting name/constant rows.

1. `rets.cs` (Mono.Cecil): `mono rets.exe <Game>_Data/Managed > rets-<tag>.tsv`
   lists every internal call with arity, static flag and return kind.
2. `classify_ida.py` (IDAPython, headless): run on a copy of each
   `UnityPlayer.dll` with `idat64 -A "-Sclassify_ida.py stubs-<tag>.tsv want.txt"`,
   where `want.txt` holds the `Type::name` keys of interest. It resolves the
   registration of each name (2018.2+/2019.4: `lea rdx, fn; lea rcx, name`;
   2017.4: a null-terminated name array followed by the function array),
   follows thunks and classifies bodies that are only a constant load
   (`xor eax,eax`, `mov eax, imm`, `xorps xmm0`) or nothing before `ret`.
3. `gen_rows.py <dir> <rows.rs>` joins them with `want.txt` into the
   version-masked rows. Names whose string is absent from a player become
   `Missing` rows (the player raises MissingMethodException); names present
   but not matched to a registration are left out.

Tags: `ec` 2017.4.24f1 (bit 1), `ai` 2018.2.21f1 (bit 2), `kks` 2019.4.9f1 (bit 4).
Memory loads into xmm0 are skipped: they may read mutable globals.
