// SPDX-License-Identifier: MPL-2.0
// CrySirror's replacement of the WebGL layer of Visual Novel Maker's
// ENGINE.js, evaluated right after it. ENGINE's own objects (Bitmap, Font,
// Viewport, Sprite, Tilemap, Window, Renderer_OpenGL's quad batching) keep
// running; what touched WebGL is replaced:
//  - Texture2D: a texture is its source element (canvas or image); pixel
//    and render-target textures are canvases.
//  - gs.Buffer / gs.FrameBuffer / Shader: data holders without a device.
//  - Effect.get(bits): the engine's composed GLSL (fragment template and
//    feature infos) as a shared layer program; set*Value records uniforms.
//  - Renderer_OpenGL.render: every render task becomes one draw record of
//    the shared frame (`__cs('frame')`), with the task's texture, quad,
//    clip, blend, opacity and program.
//  - Graphics_OpenGL: the frame loop, freeze/transition and snapshots.
(function (global) {
    'use strict';
    var cs = __cs;
    var W = function () { return Graphics.width; }, H = function () { return Graphics.height; };

    // A record's source element: [kind, id] (0 canvas, 1 image).
    function srcOf(el) {
        if (!el) return null;
        if (el._csId) return [0, el._csId];
        if (el._csImage) return [1, el._csImage];
        return global.__srcOf ? global.__srcOf(el) : null;
    }

    // ---- $gl --------------------------------------------------------------
    // ENGINE code outside the replaced classes still names WebGL enums (for
    // example the buffer targets of the renderer's constructor). `$gl`
    // answers those constants; a WebGL call reaching it is an error naming
    // the call, since every drawing path goes through this file.
    var GL = { ARRAY_BUFFER: 34962, ELEMENT_ARRAY_BUFFER: 34963, STATIC_DRAW: 35044, DYNAMIC_DRAW: 35048, STREAM_DRAW: 35040,
        TEXTURE_2D: 3553, TEXTURE0: 33984, TEXTURE1: 33985, TEXTURE2: 33986, RGBA: 6408, RGB: 6407, ALPHA: 6406, LUMINANCE: 6409, UNSIGNED_BYTE: 5121, FLOAT: 5126, UNSIGNED_SHORT: 5123,
        NEAREST: 9728, LINEAR: 9729, NEAREST_MIPMAP_NEAREST: 9984, LINEAR_MIPMAP_NEAREST: 9985, LINEAR_MIPMAP_LINEAR: 9987, FRONT: 1028, BACK: 1029, FRONT_AND_BACK: 1032, TEXTURE_MAG_FILTER: 10240, TEXTURE_MIN_FILTER: 10241,
        TEXTURE_WRAP_S: 10242, TEXTURE_WRAP_T: 10243, CLAMP_TO_EDGE: 33071, REPEAT: 10497, MIRRORED_REPEAT: 33648,
        FRAMEBUFFER: 36160, COLOR_ATTACHMENT0: 36064, COLOR_BUFFER_BIT: 16384, DEPTH_BUFFER_BIT: 256, STENCIL_BUFFER_BIT: 1024,
        TRIANGLES: 4, TRIANGLE_STRIP: 5, BLEND: 3042, DEPTH_TEST: 2929, SCISSOR_TEST: 3089, CULL_FACE: 2884,
        SRC_ALPHA: 770, ONE_MINUS_SRC_ALPHA: 771, ONE: 1, ZERO: 0, SRC_COLOR: 768, ONE_MINUS_SRC_COLOR: 769, DST_ALPHA: 772, ONE_MINUS_DST_ALPHA: 773,
        DST_COLOR: 774, ONE_MINUS_DST_COLOR: 775, SRC_ALPHA_SATURATE: 776, FUNC_ADD: 32774,
        VERTEX_SHADER: 35633, FRAGMENT_SHADER: 35632, COMPILE_STATUS: 35713, LINK_STATUS: 35714, UNPACK_FLIP_Y_WEBGL: 37440, UNPACK_PREMULTIPLY_ALPHA_WEBGL: 37441 };
    // The WebGL calls ENGINE makes itself, outside the replaced classes: the
    // Live2D objects upload their model textures (a texture is the image it
    // was given) and set the face culled while drawing into the offscreen
    // texture; viewport/scissor/clear around those draws act through the
    // records (a Live2D draw clears its target itself); the blend function
    // and capability resets around them change nothing a record carries
    // (each task carries its blend type).
    var glState = { texture: null, cullFace: GL.BACK };
    GL.createTexture = function () { return { _csTexture: true, source: null }; };
    GL.bindTexture = function (target, t) { glState.texture = t; };
    GL.texImage2D = function () {
        var source = arguments[arguments.length - 1];
        if (glState.texture) glState.texture.source = source;
    };
    GL.deleteTexture = function (t) { if (t) t.source = null; };
    GL.cullFace = function (mode) { glState.cullFace = mode; };
    ['texParameteri', 'pixelStorei', 'activeTexture', 'generateMipmap', 'viewport', 'scissor', 'clearColor', 'clear', 'blendFunc', 'enable', 'disable'].forEach(function (k) { GL[k] = function () {}; });
    global.$gl = new Proxy(GL, {
        get: function (t, k) {
            if (k in t) return t[k];
            if (typeof k === 'string' && /^[A-Z0-9_]+$/.test(k)) throw new Error('VNM: WebGL enum $gl.' + k + ' is not in the CrySirror table');
            if (k === 'canvas') return null;
            return function () { throw new Error('VNM: WebGL call $gl.' + String(k) + ' reached the CrySirror renderer'); };
        }
    });

    // ---- Textures -------------------------------------------------------
    var nextPow2 = Math.nextPow2 || function (v) { var p = 1; while (p < v) p <<= 1; return p; };
    function Texture2D(a, b, c, d, e) {
        this.isPowerOf2 = true;
        this.filter = Texture2D.filter;
        this.mipmap = e != null && e;
        if (typeof a === 'string') this.createFromFile(a, b);
        else if (typeof a === 'number') this.createTexture(a, b, c, d, e);
        else if (a instanceof Uint8Array) this.createFromPixels(a, b, c, d, e);
        else if (typeof a === 'object') this.createFromImage(a, false, b);
        Texture2D.textures.push(this);
    }
    Texture2D.filter = 0;
    Texture2D.textures = [];
    var T = Texture2D.prototype;
    T._pot = function () { this.isPowerOf2 = nextPow2(this.width) === this.width && nextPow2(this.height) === this.height; };
    T._canvas = function (w, h) {
        var c = document.createElement('canvas');
        c.width = Math.max(1, w); c.height = Math.max(1, h);
        return c;
    };
    T.setFilter = function (f) { this.filter = f; };
    T.bind = function () {};
    T.unbind = function () {};
    T.dispose = function () { var i = Texture2D.textures.indexOf(this); if (i >= 0) Texture2D.textures.splice(i, 1); this.source = null; };
    // Render targets and empty textures (the screen, frozen frames).
    T.createTexture = function (w, h, format, target, mipmap) {
        this.width = this.realWidth = w; this.height = this.realHeight = h;
        this.isLoaded = true; this._pot();
        this.target = !!target;
        this.source = this._canvas(w, h);
    };
    T.setImageData = function (bitmap) { if (bitmap) this.source = bitmap.image; };
    T.createFromPixels = function (px, w, h, mipmap, flipY) {
        this.width = w || 1; this.height = h || 1;
        this.realWidth = mipmap ? nextPow2(this.width) : this.width;
        this.realHeight = mipmap ? nextPow2(this.height) : this.height;
        this.isLoaded = true; this._pot();
        var c = this._canvas(this.width, this.height), ctx = c.getContext('2d');
        var img = ctx.createImageData(this.width, this.height), row = this.width * 4;
        for (var y = 0; y < this.height; y++) {
            var from = (flipY ? this.height - 1 - y : y) * row;
            img.data.set(px.subarray(from, from + row), y * row);
        }
        ctx.putImageData(img, 0, 0);
        this.source = c;
    };
    T.createFromImage = function (img, mipmap) {
        this.width = img.width || 1; this.height = img.height || 1;
        this.realWidth = mipmap ? nextPow2(this.width) : this.width;
        this.realHeight = mipmap ? nextPow2(this.height) : this.height;
        this.isLoaded = true; this._pot();
        this.source = img;
    };
    T.createFromFile = function (path) {
        var self = this;
        this.filePath = path; this.isLoaded = false;
        this.image = new Image();
        this.image.onload = function () {
            self.width = self.image.width; self.height = self.image.height;
            self.realWidth = nextPow2(self.width); self.realHeight = nextPow2(self.height);
            self._pot(); self.source = self.image; self.isLoaded = true;
        };
        this.image.src = path;
    };
    global.Texture2D = Texture2D;
    if (global.gs) gs.Texture2D = Texture2D;

    function Buffer(type, data, itemSize, itemCount, usage) { this.type = type; this.data = data; this.itemSize = itemSize; this.itemCount = itemCount; this.usage = usage; this.id = {}; }
    Buffer.prototype = { dispose: function () { this.id = null; }, setData: function (d) { this.data = d; }, setSubData: function () {}, bind: function () {}, unbind: function () {} };
    gs.Buffer = Buffer;
    function FrameBuffer() { this.id = {}; this.texture = null; }
    FrameBuffer.prototype = {
        bind: function () { Graphics._target = this; },
        unbind: function () { Graphics._target = null; },
        setTexture: function (t) { this.texture = t; },
        dispose: function () {}
    };
    gs.FrameBuffer = FrameBuffer;
    var Shader = global.Shader;
    function GLFreeShader(source, type) { this.source = source; this.type = type; this.id = {}; }
    GLFreeShader.defaultShaders = Shader.defaultShaders;
    GLFreeShader.prototype.dispose = function () {};
    global.Shader = GLFreeShader;

    // ---- Effects as layer programs -------------------------------------
    var Effect = gs.Effect;
    // The fragment GLSL of a feature mask, rewritten for the shared program
    // translator: the vertex colour becomes a uniform (only its alpha, the
    // task opacity, is read), texels are un-premultiplied as WebGL samples
    // them, and the result is premultiplied for the layer presenter.
    // `nearest`: the layer image is read as through a NEAREST sampler.
    function composeGlsl(bits, nearest) {
        var info = Effect.createFragmentInfo(bits);
        var tilemap = (bits & 4) !== 0;
        if (tilemap) info = tilemapInfo(info);
        var src = GLFreeShader.defaultShaders['fragment-shader-template']
            .replace(/\{DEFINES\}/gi, info.defines.join('\n'))
            .replace(/\{UNIFORMS\}/gi, info.uniforms.join('\n'))
            .replace(/\{VARYING\}/gi, info.varying.filter(function (v) { return v.indexOf('vColor') < 0; }).join('\n') + '\nuniform vec4 vColor;')
            .replace(/\{FUNCTIONS\}/gi, info.functions.join('\n'))
            .replace(/\{FUNCTION_CALLS\}/gi, info.functionCalls.join('\n') + '\n    gl_FragColor.rgb *= gl_FragColor.a;');
        if (info.varying.join('').indexOf('textureCoord') < 0) src = src.replace('uniform vec4 vColor;', 'varying vec2 textureCoord;\nuniform vec4 vColor;');
        if (tilemap) {
            // The tilemap vertex stage's varyings, per fragment: the quad's
            // texture coordinate is its vertexTexture (0..1 over the screen).
            var head = 'void tilemap()\n{\n';
            if (src.indexOf(head) < 0) throw new Error('VNM: tilemap fragment function not found in the shader template');
            src = src.replace(head, head + '    vec2 pixelCoord = (textureCoord * viewportSize) + viewportOrigin;\n' +
                '    vec2 dataTextureCoord = pixelCoord * invDataTextureSize / autotileSettings.y;\n');
            // ENGINE binds the data texture with filter 0 (NEAREST).
            src = snapReads(src, 'DataTexture', 'invDataTextureSize');
        }
        if (nearest) src = snapReads(src.replace('uniform vec4 vColor;', 'uniform vec4 vColor;\nuniform vec2 cs_TexelSize;'), 'Texture0', 'cs_TexelSize');
        return unpremultiplyReads(src);
    }
    // Reads of `sampler` as through a NEAREST sampler of an 8-bit texture:
    // at the centre of the texel holding the coordinate, which a linear
    // sampler returns unblended, and quantized to the texel's k/255 (the
    // shared sampler's sRGB round trip is off by rounding, and ENGINE's
    // tilemap compares data texels exactly). `texel`: the uniform 1/size.
    function snapReads(src, sampler, texel) {
        var out = '', i = 0, key = 'texture2D(' + sampler + ',';
        for (;;) {
            var p = src.indexOf(key, i);
            if (p < 0) { out += src.slice(i); break; }
            var depth = 1, q = p + key.length, end = -1, comma = -1;
            for (; q < src.length; q++) {
                var ch = src[q];
                if (ch === '(') depth++;
                else if (ch === ')') { depth--; if (depth === 0) { end = q; break; } }
                else if (ch === ',' && depth === 1 && comma < 0) comma = q;
            }
            if (end < 0) throw new Error('VNM: unbalanced texture2D(' + sampler + ') read');
            var coord = src.slice(p + key.length, comma < 0 ? end : comma);
            out += src.slice(i, p) + 'cs_unorm8(' + key + ' (floor((' + coord + ') / ' + texel + ') + 0.5) * ' + texel + src.slice(comma < 0 ? end : comma, end + 1) + ')';
            i = end + 1;
        }
        var helper = 'vec4 cs_unorm8(vec4 c) { return floor(c * 255.0 + 0.5) / 255.0; }\n';
        var at = out.indexOf('#ifdef');
        return at < 0 ? helper + out : out.slice(0, at) + helper + out.slice(at);
    }
    // The fragment info of a tilemap mask without the vertex-stage varyings
    // (pixelCoord, dataTextureCoord), with the vertex uniforms they read.
    function tilemapInfo(info) {
        var varying = info.varying.filter(function (v) { return v.indexOf('pixelCoord') < 0 && v.indexOf('dataTextureCoord') < 0; });
        var uniforms = info.uniforms.slice();
        ['uniform vec2 viewportSize;', 'uniform vec2 viewportOrigin;', 'uniform vec2 invDataTextureSize;'].forEach(function (u) { if (uniforms.indexOf(u) < 0) uniforms.push(u); });
        return { defines: info.defines, uniforms: uniforms, varying: varying, functions: info.functions, functionCalls: info.functionCalls };
    }
    function unpremultiplyReads(src) {
        var out = '', i = 0, key = 'texture2D(';
        for (;;) {
            var p = src.indexOf(key, i);
            if (p < 0) { out += src.slice(i); break; }
            var depth = 0, q = p + key.length - 1;
            for (; q < src.length; q++) {
                if (src[q] === '(') depth++;
                else if (src[q] === ')') { depth--; if (depth === 0) break; }
            }
            out += src.slice(i, p) + 'cs_straight(' + src.slice(p, q + 1) + ')';
            i = q + 1;
        }
        var helper = 'vec4 cs_straight(vec4 c) { return c.a > 0.0 ? vec4(c.rgb / c.a, c.a) : vec4(0.0); }\n';
        var at = out.indexOf('#ifdef');
        return at < 0 ? helper + out : out.slice(0, at) + helper + out.slice(at);
    }
    var layouts = {};
    function layoutOf(glsl) {
        if (!(glsl in layouts)) {
            var l = cs('program', glsl);
            if (typeof l === 'string') { cs('log', 3, 'VNM shader translation: ' + l); layouts[glsl] = null; }
            else layouts[glsl] = l;
        }
        return layouts[glsl];
    }
    function GLFreeEffect(bits, nearest) {
        this.bits = bits; this.glsl = composeGlsl(bits, nearest); this.values = {}; this.samplers = {};
    }
    var E = GLFreeEffect.prototype;
    E.use = function () {};
    E.dispose = function () {};
    E.setIntegerValue = function (n, v) { this.samplers[n] = v; this.values[n] = [v]; };
    E.setIntegerValues = function (n, v) { this.values[n] = Array.prototype.slice.call(v); };
    E.setFloatValue = function (n, v) { this.values[n] = [v]; };
    E.setFloatValues = function (n, v) { this.values[n] = Array.prototype.slice.call(v); };
    E.setVector2Value = function (n, a, b) { this.values[n] = [a, b]; };
    E.setVector2Values = function (n, v) { this.values[n] = Array.prototype.slice.call(v); };
    E.setVector3Value = function (n, a, b, c) { this.values[n] = [a, b, c]; };
    E.setVector3Values = function (n, v) { this.values[n] = Array.prototype.slice.call(v); };
    E.setVector4Value = function (n, a, b, c, d) { this.values[n] = [a, b, c, d]; };
    E.setVector4Values = function (n, v) { this.values[n] = Array.prototype.slice.call(v); };
    E.setMatrixValue = function (n, v) { this.values[n] = Array.prototype.slice.call(v); };
    // The std140 words of the recorded uniform values.
    E.params = function () {
        var l = layoutOf(this.glsl);
        if (!l) return null;
        var words = new ArrayBuffer(Math.max(16, l[0])), f = new Float32Array(words), n = new Int32Array(words);
        for (var k = 0; k < l[2].length; k++) {
            var u = l[2][k], v = this.values[u[0]];
            if (!v) continue;
            var comps = u[2], count = u[4], at = u[5] / 4, stride = u[6] / 4 || comps;
            for (var e = 0, j = 0; e < count; e++)
                for (var c = 0; c < comps && j < v.length; c++, j++) {
                    if (u[1]) n[at + e * stride + c] = v[j] | 0; else f[at + e * stride + c] = v[j];
                }
        }
        return Array.prototype.slice.call(new Uint32Array(words));
    };
    var effectCache = {};
    Effect.get = function (bits, nearest) {
        var key = nearest ? bits + 'n' : bits;
        return effectCache[key] || (effectCache[key] = new GLFreeEffect(bits, nearest));
    };
    Effect.prototype.use = function () {};

    // ---- The renderer ---------------------------------------------------
    var R = Renderer_OpenGL.prototype;
    R.reset = function () { this.blendType = 0; this.opacity = 255; };
    R.dispose = function () {};
    R.setTexture = function (t, unit) { if (unit == null) this.texture = t; };
    R._clipRect = function (r) { this.clip.set(r.x, r.y, r.width, r.height); };
    R.clipRect = function (r) { this.clip.set(r.x, r.y, r.width, r.height); };
    R.clipTo = function (x, y, w, h) { this.clip.set(x, y, w, h); };
    var origDrawBitmap = R.drawBitmap;
    R.drawBitmap = function () { return origDrawBitmap.apply(this, arguments); };
    // Blend modes of the original glBlendFunc settings: 1 (SRC_ALPHA, ONE)
    // is additive; 2 (SRC_ALPHA_SATURATE, ONE_MINUS_SRC_COLOR) is drawn as
    // screen (inferred: no shared blend has that exact equation).
    var BLEND = { 0: 0, 1: 1, 2: 3 };
    // Feature bits of a task, as Renderer_OpenGL.render computes them.
    function taskBits(t) {
        var a = 0, tex = t.texture, d = t.mask && t.mask.source;
        var addon = false;
        if (t.effects) for (var i = 0; i < t.effects.list.length; i++) { var s = t.effects.list[i]; if (s.enabled) { a |= s.id; addon = addon || s.type === 0; } }
        if (t.tilemap) a |= 4; else if (tex) { if (!addon) a = a | 1; } else a |= 8;
        if (t.tiling) a |= tex && tex.isPowerOf2 ? 1 : 2;
        var D = t.tone, C = t.color;
        var tone = D && (D.red !== 0 || D.green !== 0 || D.blue !== 0 || D.grey !== 0), color = C && C.alpha > 0;
        if (tone) a |= 16;
        if (color) a |= 32;
        if (d) a |= t.mask.type === 0 ? 64 : t.mask.type === 1 ? 128 : 0;
        return { bits: a, tone: tone, color: color, mask: d };
    }
    R.render = function () {
        var g = Graphics, vd = this.vertexData, n = this.renderTaskIndex;
        for (var f = 0; f < n; f++) {
            var t = this.renderTasks[f], o = f * 20;
            g._emitTask(t, vd, o, this);
        }
        this.renderTaskIndex = 0;
    };
    R.drawTasks = function () {};
    R.drawBuffer = function () {};
    // Screen effects over a rectangle (Viewport.draw with tone or effects).
    // The original copies the screen into Graphics.offscreenTexture and
    // draws that texture's rectangle back in place through the task's
    // program, with blending off. Here a task textured with the offscreen
    // texture becomes a backdrop record: the frame drawn beneath it, read
    // back under the same rectangle.
    R.prepareScreenRect = function () { this.render(); Graphics.offscreenTexture._csL2d = null; };
    // With `mipmap` the original rebuilds the copy's mip levels
    // (generateMipmap) and Texture2D.setFilter changes the filters only when
    // the filter differs, leaving the min filter's mipmapped state of the
    // last change (the texture is created mipmapped). Level reads (lod_blur's
    // bias) need both: the record is then a mipmapped backdrop.
    R.drawScreenRect = function (r, mipmap, filter) {
        var off = Graphics.offscreenTexture;
        if (filter !== null && filter !== undefined && filter !== off.filter) { off.filter = filter; off._minMip = !!mipmap; }
        this._mipRead = !!mipmap && off._minMip !== false;
        mat2d.identity(this.transform_);
        this.transformVector_[0] = r.x; this.transformVector_[1] = r.y;
        mat2d.translate(this.transform_, this.transform_, this.transformVector_);
        this.transformVector_[0] = r.width; this.transformVector_[1] = r.height;
        mat2d.scale(this.transform_, this.transform_, this.transformVector_);
        this.transform = this.transform_;
        this.setTexture(off);
        this.setSourceRectangle(r.x, r.y, r.width, r.height);
        this.drawTransform();
        this.render();
        this._mipRead = false;
    };
    R.changeTone = function (r) { return this.drawScreenRect(r); };
    // Renderer.blur's passes draw the offscreen copy of the screen back over
    // the rectangle with `visualEffect` set to vBlurEffect/hBlurEffect, which
    // no ENGINE build assigns and render() never reads: each pass redraws
    // the screen under the renderer's current tone, colour and opacity.
    R.blur = function (r, n) {
        this.render();
        mat2d.identity(this.transform_);
        this.transformVector_[0] = r.x; this.transformVector_[1] = r.y;
        mat2d.translate(this.transform_, this.transform_, this.transformVector_);
        this.transformVector_[0] = r.width; this.transformVector_[1] = r.height;
        mat2d.scale(this.transform_, this.transform_, this.transformVector_);
        this.transform = this.transform_;
        var passes = 2 * (Math.abs(n | 0) + 1);
        for (var k = 0; k < passes; k++) {
            this.setTexture(Graphics.offscreenTexture);
            this.setSourceRectangle(r.x, r.y, r.width, r.height);
            this.drawQuad(this.position, this.size);
            this.render();
        }
        this.visualEffect = null;
    };
    // ENGINE's drawTransition uses `this.transitionEffect`, which no build
    // creates; the original fails there with a TypeError.
    R.drawTransition = function () { throw new TypeError('VNM Renderer.drawTransition: ENGINE has no transitionEffect'); };
    // As the original: the object draws itself (through live2d.js and
    // `Graphics._live2dDraw`).
    R.drawLive2D = function (o) { return o.draw_(); };

    // ---- The frame loop -------------------------------------------------
    var G = Graphics_OpenGL.prototype;
    G.initialize = function (w, h, parent, keepRatio) {
        this.canvas = document.createElement('canvas');
        this.canvas.width = w; this.canvas.height = h;
        this.keepRatio = keepRatio == null || keepRatio;
        this.width = w; this.height = h;
        this.customCursor = null; this.frameStartTime = 0; this.frameTime = 0;
        this.onFocusReceive = null; this.onFocusLost = null; this.frameRate = 60;
        this.context = null;
        this.graphics = [];
        this.viewport = new Viewport(0, 0, w, h);
        // Renderer_OpenGL reads its canvas from the GL context it is given.
        this.renderer = new Renderer({ canvas: this.canvas });
        this.screenTexture = new Texture2D(w, h, null, true, false);
        this.offscreenTexture = new Texture2D(nextPow2(w), nextPow2(h), null, false, true);
        this.frameBuffer = new gs.FrameBuffer();
        this.frameCount = 0; this.paused = false; this.stopped = false;
        this.x = 0; this.y = 0; this.scaleFactorX = 1; this.scaleFactorY = 1;
        this._recs = []; this._programs = [];
        var self = this;
        this.onEachFrame = function (cb) {
            var step = function (ts) { if (self.stopped) return; cb(ts); requestAnimationFrame(step); };
            requestAnimationFrame(step);
        };
        (parent || document.body).appendChild(this.canvas);
    };
    G.dispose = function () { if (this.onDispose) this.onDispose(); };
    G.onResize = function () { this.x = 0; this.y = 0; this.scaleFactorX = 1; this.scaleFactorY = 1; };
    G.clear = function () {};
    G.isFullscreen = function () { return !!this._fullscreen; };
    G.enterFullscreen = function () { this._fullscreen = true; };
    G.leaveFullscreen = function () { this._fullscreen = false; };

    var REC = 25;
    // A Live2D model draw (`CubismRenderer_WebGL.drawModel` of live2d.js):
    // into the offscreen texture while ENGINE renders there (its Live2D
    // objects do, then draw that texture as a sprite), else onto the screen.
    // The offscreen texture becomes a render target owned by the model: a
    // clearing record, the model's mesh record (kind 9) routed into it, and
    // the sprite task presenting it (`_emitTask`).
    var l2dWarned = {};
    G._live2dDraw = function (model, textures, mvp, version) {
        var srcs = [];
        for (var i = 0; i < textures.length; i++) {
            var src = textures[i] && srcOf(textures[i].source);
            if (!src) {
                if (!l2dWarned[model]) { l2dWarned[model] = true; cs('log', 3, 'Live2D model ' + model + ': texture ' + i + ' has no image'); }
                return;
            }
            srcs.push(src);
        }
        var off = this.offscreenTexture, into = this.frameBuffer.texture === off;
        var base = 0x40000000 + model * 4, target = into ? base : -1;
        var id = cs('l2d', version === 2 ? 'draw2' : 'draw', model, JSON.stringify(srcs), JSON.stringify(Array.prototype.slice.call(mvp)), this.width, this.height, into, glState.cullFace === GL.FRONT);
        if (into) {
            this._recs.push(4, 0, 0, 0, 1, 1, this.width, 0, 0, this.height, 0, 0, 1, 0, 0xffffff, -1, 0, 0, -1, -1, 0, base + 1, target, -1, 0);
            off._csL2d = base;
        }
        this._recs.push(9, id, 0, 0, this.width, this.height, 1, 0, 0, 1, 0, 0, 1, 0, 0xffffff, -1, 0, 0, -1, -1, 0, base + 2, target, -1, 0);
    };
    // One draw record from a render task's quad (vertex layout of
    // Renderer_OpenGL: x, y, u, v, colour per corner; corners TL, TR, BL, BR).
    G._emitTask = function (t, vd, o, renderer) {
        var info = taskBits(t), tex = t.texture;
        var src = null, rw = 1, rh = 1;
        var backdrop = tex && tex === this.offscreenTexture;
        if (tex) {
            if (tex.target && tex === this.screenTexture) return;
            src = backdrop ? (tex._csL2d ? [3, 0] : [5, renderer._mipRead ? 1 : 0]) : srcOf(tex.source);
            if (!src) return;
            // A tilemap quad spans its data texture's whole power-of-two
            // area (0..1); the record samples the data canvas itself, and
            // the program's texel sizes are the canvas's.
            if (t.tilemap) { rw = tex.source.width; rh = tex.source.height; }
            else { rw = tex.realWidth; rh = tex.realHeight; }
        }
        var x1 = vd[o], y1 = vd[o + 1], x2 = vd[o + 5], y2 = vd[o + 6], x3 = vd[o + 10], y3 = vd[o + 11];
        var u1 = vd[o + 2] * rw, v1 = vd[o + 3] * rh, u2 = vd[o + 7] * rw, v3 = vd[o + 13] * rh;
        var sx = u1, sy = v1, sw = u2 - u1, sh = v3 - v1;
        var ox = x1, oy = y1, ax = x2 - x1, ay = y2 - y1, cx = x3 - x1, cy = y3 - y1;
        if (!tex) { sx = 0; sy = 0; sw = 1; sh = 1; }
        if (sw === 0 || sh === 0) return;
        if (sw < 0) { sx += sw; sw = -sw; ox += ax; oy += ay; ax = -ax; ay = -ay; }
        if (sh < 0) { sy += sh; sh = -sh; ox += cx; oy += cy; cx = -cx; cy = -cy; }
        var a = ax / sw, b = ay / sw, c = cx / sh, d = cy / sh;
        if (tex && !t.tiling && !t.tilemap) {
            // WebGL clamps coordinates past the image to the edge texels;
            // the record keeps the image's own part of the quad (inferred
            // equal when those edges are transparent, as for text and UI
            // bitmaps). A backdrop keeps the screen's part.
            var tw = backdrop ? this.width : tex.width, th = backdrop ? this.height : tex.height;
            var x0 = Math.max(0, sx), y0 = Math.max(0, sy), x1 = Math.min(tw, sx + sw), y1 = Math.min(th, sy + sh);
            if (!(x1 > x0 && y1 > y0)) return;
            ox += (x0 - sx) * a + (y0 - sy) * c; oy += (x0 - sx) * b + (y0 - sy) * d;
            sx = x0; sy = y0; sw = x1 - x0; sh = y1 - y0;
        }
        if (![sx, sy, sw, sh, a, b, c, d, ox, oy].every(isFinite)) return;
        var kind = tex ? src[0] : 2, id = tex ? src[1] : 0;
        var alpha = t.opacity / 255, tint = 0xffffff, program = -1;
        if (!tex) {
            // color_quad: the colour itself, without the task opacity.
            var C = t.color || renderer.color;
            tint = ((C.red & 255) << 16) | ((C.green & 255) << 8) | (C.blue & 255);
            alpha = C.alpha / 255;
        } else if ((info.bits & ~3) !== 0 || t.effects && t.effects.list.length || backdrop && tex.filter === 0) {
            program = this._program(t, info, kind === 5 && id === 1);
            if (program === null) return;
            if (program >= 0) alpha = 1;
        }
        var clip = t.clip;
        // Sampling: repeat for tiling; nearest for tilemaps (filter 0 while
        // ENGINE binds their textures). A NEAREST backdrop is read so in its
        // program.
        var sampling = t.tiling ? 1 : t.tilemap ? 2 : 0;
        // A presenter (kind 3) is keyed by the target it shows.
        var key = kind === 3 ? tex._csL2d : this._recs.length / REC;
        if (kind === 3) tex._csL2d = null;
        this._recs.push(kind, id, sx, sy, sw, sh, a, b, c, d, ox, oy, alpha, BLEND[t.blendMode] || 0, tint, -1,
            clip.x, clip.y, clip.width, clip.height, sampling, key, -1, program, 0);
    };
    // The program of a task: the composed effect GLSL and its uniforms.
    G._program = function (t, info, mip) {
        var backdrop = t.texture === this.offscreenTexture, nearest = backdrop && t.texture.filter === 0;
        var eff = Effect.get(info.bits, nearest);
        eff.values = {};
        var images = [];
        if (nearest) eff.setVector2Value('cs_TexelSize', 1 / this.width, 1 / this.height);
        // The tilemap vertex stage sets the opacity to 1.
        eff.setVector4Value('vColor', 0, 0, 0, t.tilemap ? 1 : t.opacity / 255);
        if (t.tilemap) {
            var tm = t.tilemap, data = tm.dataBitmap, set = tm.tilesetBitmap;
            if (!set.texture) set.texture = new Texture2D(set.image);
            var ssrc = srcOf(set.texture.source);
            if (!ssrc) return -1;
            images.push(ssrc[0], ssrc[1]);
            eff.setVector2Value('viewportSize', Graphics.width, Graphics.height);
            eff.setVector2Value('viewportOrigin', tm.ox, tm.oy);
            eff.setVector2Value('autotileSettings', tm.autotileAreaStart, tm.tileSize);
            eff.setFloatValue('autotileOffset', tm.autotileOffset);
            // Texel sizes of the canvases the record samples (the original's
            // power-of-two textures hold the same texels at the same pixels).
            eff.setVector2Value('invTilesetTextureSize', 1 / set.texture.source.width, 1 / set.texture.source.height);
            eff.setVector2Value('invDataTextureSize', 1 / data.texture.source.width, 1 / data.texture.source.height);
        }
        if (info.tone) eff.setVector4Value('Tone', t.tone.red, t.tone.green, t.tone.blue, t.tone.grey);
        if (info.color) eff.setVector4Value('Color', t.color.red, t.color.green, t.color.blue, t.color.alpha);
        if (t.tiling && t.texture && !t.texture.isPowerOf2) eff.setVector2Value('TextureMax', t.texture.width / t.texture.realWidth, t.texture.height / t.texture.realHeight);
        if (info.mask) {
            var m = t.mask, ms = m.source;
            if (ms && !ms.texture && ms.image) ms.texture = new Texture2D(ms.image);
            var msrc = ms && ms.texture ? srcOf(ms.texture.source) : null;
            if (!msrc) return -1;
            images.push(msrc[0], msrc[1]);
            if (m.type === 0) eff.setVector2Value('MaskOffset', m.ox / ms.width, m.oy / ms.height);
            else { eff.setFloatValue('CurrentValue', m.value / 255); eff.setFloatValue('Vague', m.vague / 255); }
        }
        // Effect setups read texel sizes from the task texture; a backdrop
        // samples the frame itself (mipmapped: the power-of-two copy).
        var setupTex = backdrop ? { width: this.width, height: this.height, realWidth: mip ? nextPow2(this.width) : this.width, realHeight: mip ? nextPow2(this.height) : this.height } : t.texture;
        if (t.effects) for (var i = 0; i < t.effects.list.length; i++) {
            var s = t.effects.list[i];
            if (!s.enabled) continue;
            s.setup(eff, t, setupTex);
        }
        var params = eff.params();
        if (!params) return -1;
        this._programs.push([eff.glsl, params, images]);
        return this._programs.length - 1;
    };
    G._submit = function () {
        var recs = this._recs, programs = this._programs;
        this._recs = []; this._programs = [];
        this.offscreenTexture._csL2d = null;
        cs('frame', recs, programs, this.width, this.height);
    };
    // A snapshot of what the viewport draws now, as a canvas element.
    G._capture = function () {
        this._recs = []; this._programs = [];
        this.viewport.draw(); this.renderer.render();
        var id = cs('snapshot', this._recs, this._programs, this.width, this.height);
        this._recs = []; this._programs = [];
        // A canvas element over the captured native canvas.
        var c = document.createElement('canvas');
        cs('free', 0, c._csId);
        c._csId = id; c._w = this.width; c._h = this.height;
        return c;
    };
    G.update = function () {
        if (this.customCursor) { this.customCursor.x = Input.Mouse.x; this.customCursor.y = Input.Mouse.y; }
        this.viewport.update();
        if (this.transitionData) this.updateTransition();
        else if (this.frozen && this.frozenScreenTexture) this._fullScreen(this.frozenScreenTexture, 255);
        else { this.viewport.draw(); this.renderer.render(); }
        // Graphics.frameCount advances in the game's frame callback
        // (gs.Main.updateFrame), not here.
        this._submit();
    };
    G._fullScreen = function (tex, opacity) {
        var src = srcOf(tex.source);
        if (!src) return;
        this._recs.push(src[0], src[1], 0, 0, this.width, this.height, 1, 0, 0, 1, 0, 0, opacity / 255, 0, 0xffffff, -1, 0, 0, this.width, this.height, 0, this._recs.length / REC, -1, -1, 0);
    };
    G.snapshotToTexture = function (t) { t.source = this._capture(); };
    G.snapshotAsTexture = function () { var t = new Texture2D(this.width, this.height, null, true, false); t.source = this._capture(); return t; };
    G.snapshot = function () { return new Bitmap(this._capture(), true); };
    G.snapshotAsData = function () {
        var c = this._capture(), d = c.getContext('2d').getImageData(0, 0, this.width, this.height).data;
        return new Uint8Array(d.buffer.slice(0));
    };
    G.freeze = function () {
        if (this.frozen) return;
        this.frozen = true;
        this.frozenScreenTexture = new Texture2D(this.width, this.height, null, true, false);
        this.snapshotToTexture(this.frozenScreenTexture);
    };
    G.transition = function (duration, bitmap, vague) {
        if (!this.frozenScreenTexture) return;
        this.transitionSnapshot = new Texture2D(this.width, this.height, null, true, false);
        this.snapshotToTexture(this.transitionSnapshot);
        this._transition(this.frozenScreenTexture, this.transitionSnapshot, duration, bitmap, vague);
        this.update();
    };
    // Default transition: the frozen frame, then the new one at the
    // current alpha. With a bitmap: the new frame, then the frozen frame
    // through the dynamic mask of the bitmap (sampled with the screen
    // texture's flipped coordinates, as the original's bottom-up target).
    G.updateTransition = function () {
        var td = this.transitionData;
        var bitmapRule = td.transitionBitmap && td.transitionBitmap.loaded;
        td.currentAlpha = bitmapRule ? Math.min(td.currentAlpha + 255 / td.duration, 255) : td.currentAlpha;
        if (bitmapRule) {
            this._fullScreen(td.targetTexture, 255);
            var tb = td.transitionBitmap;
            if (!tb.texture) tb.texture = new Texture2D(tb.image);
            var msrc = srcOf(tb.texture.source), src = srcOf(td.sourceTexture.source);
            if (msrc && src) {
                var eff = Effect.get(1 | 128);
                eff.values = {};
                eff.setVector4Value('vColor', 0, 0, 0, 1);
                eff.setFloatValue('CurrentValue', td.currentAlpha / 255);
                eff.setFloatValue('Vague', td.vague / 255);
                var params = eff.params();
                if (params) {
                    this._programs.push([eff.glsl.replace('texture2D(Texture1, textureCoord)', 'texture2D(Texture1, vec2(textureCoord.x, 1.0 - textureCoord.y))'), params, [msrc[0], msrc[1]]]);
                    this._recs.push(src[0], src[1], 0, 0, this.width, this.height, 1, 0, 0, 1, 0, 0, 1, 0, 0xffffff, -1, 0, 0, this.width, this.height, 0, this._recs.length / REC, -1, this._programs.length - 1, 0);
                }
            }
        } else {
            this._fullScreen(td.sourceTexture, 255);
            this._fullScreen(td.targetTexture, td.currentAlpha);
        }
        var done = bitmapRule ? 255 <= td.currentAlpha : 255 <= td.currentAlpha;
        if (!bitmapRule && !done) td.currentAlpha = Math.min(td.currentAlpha + 255 / td.duration, 255);
        if (done) { this.transitionData = null; this.frozenScreenTexture = null; this.frozen = false; }
    };

    // ---- Font metrics ---------------------------------------------------
    // ENGINE measures a font by laying out a span and an inline-block marker
    // at baseline/bottom alignment in the DOM; the page has no layout here, so
    // the same quantities come from the host font: ascent, the line box of a
    // `normal` line height, and their difference. Bitmap fonts keep ENGINE's
    // own branch (their BMFont header).
    var origMetrics = gs.Font.prototype.fontMetrics_;
    gs.Font.prototype.fontMetrics_ = function () {
        if (this.bitmaps && this.bitmaps.length > 0) return origMetrics.call(this);
        var m = cs('fontMetrics', this.name, this.size);
        var ascent = Math.round(m[0]), height = Math.round(m[2]);
        return { ascent: ascent, height: height, descent: height - ascent };
    };

    // ---- Objects that read or wrote WebGL textures ----------------------
    var B = Bitmap.prototype;
    B.makeMutable = function () {
        if (!this.immutable || this.error) return;
        this.immutable = false;
        var c = document.createElement('canvas');
        var w = this.texture ? this.texture.realWidth : this.width, h = this.texture ? this.texture.realHeight : this.height;
        c.width = Math.max(1, w); c.height = Math.max(1, h);
        this.context = c.getContext('2d');
        var from = this.texture ? this.texture.source : this.image;
        if (from) this.context.drawImage(from, 0, 0);
        this.image = c;
        if (this.texture) this.texture.source = c;
    };
    if (gs.Video) gs.Video.prototype.update = function () {
        if (this.loaded && !this.disposed && this.videoElement.currentTime !== this.lastCurrentTime) {
            if (this.texture) this.texture.source = this.videoElement;
            this.lastCurrentTime = this.videoElement.currentTime;
        }
    };
})(this);
