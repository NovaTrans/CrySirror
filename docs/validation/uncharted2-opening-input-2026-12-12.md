# Uncharted 2: first visit, opening tutorial, input and presentation

Scope: the first New Game from the original BCAS20097 disc, not the
return-to-wreck chapter or a direct checkpoint. The five initial Enter presses
select the ordinary menu; all action thereafter uses normal gameplay input.
1300-series entity IDs below are from this particular fresh save, not constants
used in the implementation. No controller hardware is asserted.

## Why the first prompt was absent

* The retail `train-wreck-climb-fg-ingame10.pak` Hint
  `hint-move-player-1` requests `HINT_MOVE_PLAYER` in `*hud-hint*` for
  5 seconds, repeating every 10. The unrelated `hint-climb-1` uses that
  same channel but has `off-leave-region=1` and a different region. It must
  not erase the move prompt. Native A4A50 → D45C4 records the originating
  object pair (Hint +0x30/+0x38, owner pair at manager +0x20/+0x24).
  A512C → D2718 guards removal by matching owner. The port previously removed
  the entire channel; it now guards by the originating hint. Changing the
  message within one slot invalidates the presentation content, even with
  no intervening blank frame.
* The original English text table says `Use |LA| to move Drake` and
  `Press |X| to jump`. The native formatter at 0x73dd3c consumes inline
  tokens, default left stick glyph 15 and cross glyph 5. Font-face
  switch 0x020ce8 maps face 2 to `symbol3.fnt`. Unlike the packed menu
  font, that original description uses all color channels and two textures:
  color 294a1d96 and coverage d77fd2a0 in `misc1/debugrenderingf.pak`.
  The player now draws the original atlas/metrics in the tutorial string
  rather than printing pipes or replacing the glyph with a platform emoji.
* D0448 positions the regular text independently of the optional action
  picture at 8a26d0. The latter is gated by CFB64 / F30177D8; A5C80 tests
  two optional targets and the `dpad-activate` flag read at A556C.
  All four opening tutorial Hint records leave the targets unset and set
  that bit to zero. A persistent extra triangle is therefore incorrect.
  The regular tutorial placement uses D0448's x=250 and y=height−150.
  Swapped controls and the exact PS3 text luminance/scale are not calibrated.

Evidence: `target/uncharted2-validation/ultra-1210/opening-manual-1212/`.
The pinned early build had no prompt; the intermediate ownership-only build
showed literal markup + an extra triangle. At frame 5700 of the final
formatting build the native stick graphic is visible **inline** in the move
prompt and there is no standalone triangle. Two control-identical Metal runs
use a new save, first chapter, and no movement; the full frame and matched
crops are `uncharted2-opening-hud-5700.jpg`. These comparison panels are the
port before and after, not an original-console capture. The corresponding
retail walkthrough is not a synchronized capture of this exact prompt.

## What happens when you press W or A

After original control hand-off, 94 identical simulation ticks of A moved
the player from rail #7 to #5 horizontally (about 0.54 m) in the baseline.
W started `ledge-climb-up-2` and raised the root about 0.92 m. This is not
proof W was valid. The first-grip capture has the specific native data:

* actual grip: `trn-wrk-rail-1`, body 1298 edge 7 (flags 0xa005, no CAN_STAND);
  links 5 and 9. All 12 features in this handrail lack CAN_STAND.
* the old permissive check accepted the **rail itself** as a floor just
  0.136 m above the probe; the synthetic 0.45 m forward probe also had upright
  clearance. The nearest flagged features are ~1 m away on a **different**
  body, `train-wreck-car-b-1`, not reachable through the rail's links.
* 0x587d08 → 0x6c5f50 projects the original feature handle in one of two
  directions with 0x59aa48, tests candidate bit 1 and the candidate entry
  clearance via 0x6c5cd0. The alternate 0x6c56b0 likewise requires a projected
  valid bit-1 feature. 0x5072e4 resolves adjacency from native +0x38/+0x3a
  and preserves the same feature owner. Merely testing a nearby height did
  not implement even that necessary condition. The new negative guard rejects
  a pull-up when there is no linked standable feature; it is NOT a port of the
  entire native projection/clearance algorithm. Climbing to a different
  handhold, shimmying, jumping and scripted actor actions are separate.

## Flicker: currently bounded, not closed

With empty keyboard input on the hanging train, contiguous captures 7998–8002
have visible moving snow. Independently matched textured patches on two roof
panels, the car center and the left mountain ridge had (0,0) median displacement
in every consecutive pair (14–25 matches/region). This only rules out an
obvious persistent shrink of those objects in that stationary interval. The
camera selects its authored exterior animation at 94.6 s; that does not explain
a **local** pulse. No source has yet been identified for the exact area of the
user's reported flash; no assumption about TAA, lens zoom or weather was
applied.
