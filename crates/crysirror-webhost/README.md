# crysirror-webhost

Shared capability: a browser/NW.js page host for engines whose game logic is
shipped JavaScript. The page's own scripts run on Boa (0.21) in a worker
thread; CrySirror provides the browser, NW.js and Web Audio APIs they use
(`src/shim/browser.js`, `node.js`, `audio.js` over the natives in
`host.rs`), the Canvas 2D raster (`crysirror-image::canvas2d`), host text
metrics and glyphs, file access through the client storage overlay
(`fs.rs`), and frame submission as retained layers (`frame.rs` over
`crysirror_runtime::layer_presenter`).

An engine implements `Engine`: its id/profile, the shims replacing its
rendering library, a shim after a given page script, the libraries it
replaces, extra native ops and frame record kinds (8 and up). Users:
[RPG Maker MV/MZ](../crysirror-rmmv/README.md) (PIXI and Effekseer),
[Visual Novel Maker](../crysirror-vnm/README.md) (ENGINE.js's WebGL layer).

Page behaviour follows browsers: scripts run in document order (inline
bodies when the engine asks for them); a missing script and an exception in
a page script are reported (log, `window.onerror`) and the page goes on;
`Date`, timers and `performance.now()` share the 60 Hz frame clock from the
real start time; mouse events target the canvas under the pointer and
bubble to the document and window; key and button edges that arrive while
the page is between input polls are kept until its next poll.

Frame records (25 numbers each, `host::DrawRec`): kind 0 canvas, 1 image,
2 solid, 3 render-target presenter, 4 target clear, 5 backdrop (its source
rectangle of what the frame has drawn beneath it, through its program: a
screen effect; top-level frame only), 6 video (a video element's current
picture: its media surface), 8 and up engine records. Field 20 is
the sampling: 1 repeat, 2 nearest. A record program's further images are
canvases/images published beside the record.

Canvas text follows Chromium: `textBaseline` lines are placed from the host
font's ascent/descent (the em box is ascent and descent scaled to the font
size; hanging is 80% of the ascent), and `measureText` reports its vertical
metrics from the current baseline line. Inferences: the em box uses the
hhea metrics the host exposes (Chromium uses OS/2 typo metrics); the actual
(ink) bounding box is the font box. Web Audio `AudioParam.value`
assignments apply at once.

Video elements: loading reads the source header with the shared media
probe (`crysirror_runtime::media::probe::probe_reader`: size, duration);
play/pause/seek/volume/loop are requests to the host media service
(`MediaRequest`), whose decoded pictures the element's records draw.
`currentTime` and `ended` follow the page clock; `playbackRate` (Chromium's
range: 0 or 1/16..16) scales it and the media clock (`MediaRequest::SetRate`;
sound time-stretched while `preservesPitch`, else resampled); media events
are queued tasks; `canPlayType` answers for the shared decoders (VP8 WebM
with Vorbis/Opus, H.264/H.265/AV1 MP4 with AAC). A renderer composites the
visible `<video>` children of the body over its canvas with
`__videoOverlay`: a canvas with style opacity 0 shows nothing, and each
video is centred in its CSS (else attribute, else canvas) box and
letterboxed (`object-fit: contain`). A backdrop record with id 1 reads the
frame mipmapped over its power-of-two canvas (WebGL `generateMipmap`).
Not implemented, failing visibly: copying a video picture into a 2D canvas
(logged).

DOM: elements are nodes of type 1 (document 9) with attribute nodes
(`getAttributeNode`, `setAttributeNode`, `document.createAttribute`) and
`ownerDocument`; there is no HTML parser (`innerHTML` builds no children),
so jQuery's feature detection takes its attribute-node paths.

Tests: `cargo test --release -p crysirror-webhost`.
