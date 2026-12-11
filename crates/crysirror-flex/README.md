# crysirror-flex

Flexbox layout with Yoga 1.x semantics: a node tree with style, host
measure/baseline callbacks, Yoga's layout/measurement cache and pixel-grid
rounding. The algorithm follows `YGNodelayoutImpl` steps 1–11 of the
generation embedded by Unity 2018–2019 UIElements (no `space-evenly`, no
legacy-stretch switch); enum values match Yoga's C enums.

Users: `crysirror-unity` (`UnityEngine.Yoga.Native`). The crate is
engine-independent and has no dependencies.

Validation: unit cases from Yoga's generated fixtures (`cargo test -p
crysirror-flex`); the Unity managed `YogaNode` API in
`installed_kks_yoga_row_layout`. The managed measure trampoline has no
installed evidence yet.
