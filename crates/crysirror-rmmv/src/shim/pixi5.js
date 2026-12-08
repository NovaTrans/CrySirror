// SPDX-License-Identifier: MPL-2.0
// PIXI 5 API used by RPG Maker MZ, over the shared PIXI layer: the v5
// render/_render dispatch, Ticker and Application, the renderer systems the
// core touches, and v5 names of the display, texture and geometry classes.
// Behaviour follows pixi.js 5.x (MIT).
(function (global) {
    'use strict';
    var PIXI = global.PIXI;
    var cs = __cs;
    PIXI.VERSION = '5.3.12-crysirror';

    // ---- render dispatch: v5 objects override render() and _render() --------
    var DO = PIXI.DisplayObject.prototype, C = PIXI.Container.prototype;
    DO.render = function (renderer) { this.renderWebGL(renderer); };
    C.render = function (renderer) { PIXI.Container.prototype.renderWebGL.call(this, renderer); };
    C._render = function (renderer) { this._renderWebGL(renderer); };
    C._renderContents = function (renderer) {
        var masked = renderer._pushMask(this);
        this._render(renderer);
        for (var i = 0, n = this.children.length; i < n; i++) this.children[i].render(renderer);
        if (masked) renderer._popMask();
    };
    C.sortableChildren = false;
    C.sortChildren = function () {
        this.children.sort(function (a, b) { return (a.zIndex || 0) - (b.zIndex || 0) || (a._csOrder || 0) - (b._csOrder || 0); });
    };
    Object.defineProperty(DO, 'zIndex', { get: function () { return this._zIndex || 0; }, set: function (v) { this._zIndex = v; if (this.parent) this.parent.sortDirty = true; }, configurable: true });
    Object.defineProperty(DO, 'angle', { get: function () { return this.rotation * 180 / Math.PI; }, set: function (v) { this.rotation = v * Math.PI / 180; }, configurable: true });
    DO.getGlobalPosition = function (p) { p = p || new PIXI.Point(); var w = this.worldTransform; p.x = w.tx; p.y = w.ty; return p; };

    // ---- Ticker ------------------------------------------------------------------
    var UPDATE_PRIORITY = { INTERACTION: 50, HIGH: 25, NORMAL: 0, LOW: -25, UTILITY: -50 };
    PIXI.UPDATE_PRIORITY = UPDATE_PRIORITY;
    function Ticker() {
        this._listeners = []; this.started = false; this.autoStart = false;
        this.deltaTime = 1; this.deltaMS = 1000 / 60; this.elapsedMS = 1000 / 60; this.lastTime = -1; this.speed = 1;
        this._maxElapsedMS = 100; this._minElapsedMS = 0; this._raf = null;
        this._tick = this._tick.bind(this);
    }
    var T = Ticker.prototype;
    T.add = function (fn, ctx, priority) { return this._add(fn, ctx, priority, false); };
    T.addOnce = function (fn, ctx, priority) { return this._add(fn, ctx, priority, true); };
    T._add = function (fn, ctx, priority, once) {
        var l = { fn: fn, ctx: ctx || null, priority: priority === undefined ? 0 : priority, once: once };
        var i = 0;
        while (i < this._listeners.length && this._listeners[i].priority >= l.priority) i++;
        this._listeners.splice(i, 0, l);
        return this;
    };
    T.remove = function (fn, ctx) {
        this._listeners = this._listeners.filter(function (l) { return !(l.fn === fn && (ctx === undefined || l.ctx === (ctx || null))); });
        return this;
    };
    T.start = function () { if (!this.started) { this.started = true; this._request(); } };
    T.stop = function () { if (this.started) { this.started = false; if (this._raf !== null) cancelAnimationFrame(this._raf); this._raf = null; } };
    T.destroy = function () { this.stop(); this._listeners = []; };
    T._request = function () { if (this._raf === null && this.started) { this._raf = requestAnimationFrame(this._tick); } };
    T._tick = function (time) { this._raf = null; if (this.started) { this.update(time); this._request(); } };
    T.update = function (currentTime) {
        if (currentTime === undefined) currentTime = performance.now();
        var elapsed;
        if (currentTime > this.lastTime && this.lastTime >= 0) {
            elapsed = this.elapsedMS = currentTime - this.lastTime;
            if (elapsed > this._maxElapsedMS) elapsed = this._maxElapsedMS;
            elapsed *= this.speed;
            if (this._minElapsedMS && currentTime - this._lastFrame < this._minElapsedMS) return;
            this._lastFrame = currentTime;
            this.deltaMS = elapsed;
            this.deltaTime = this.deltaMS * PIXI.settings.TARGET_FPMS;
        }
        this.lastTime = currentTime;
        var list = this._listeners.slice();
        for (var i = 0; i < list.length; i++) {
            var l = list[i];
            l.fn.call(l.ctx, this.deltaTime);
            if (l.once) this.remove(l.fn, l.ctx);
        }
    };
    Object.defineProperty(T, 'FPS', { get: function () { return 1000 / this.elapsedMS; } });
    Object.defineProperty(T, 'count', { get: function () { return this._listeners.length; } });
    Object.defineProperty(T, 'maxFPS', { get: function () { return this._minElapsedMS ? Math.round(1000 / this._minElapsedMS) : 0; }, set: function (v) { this._minElapsedMS = v ? 1000 / v : 0; } });
    Object.defineProperty(T, 'minFPS', { get: function () { return 1000 / this._maxElapsedMS; }, set: function (v) { this._maxElapsedMS = 1000 / Math.max(1, v); } });
    PIXI.settings.TARGET_FPMS = 0.06;
    Ticker.shared = new Ticker(); Ticker.shared.autoStart = true;
    Ticker.system = new Ticker(); Ticker.system.autoStart = true;
    PIXI.Ticker = Ticker;
    PIXI.ticker = { Ticker: Ticker, shared: Ticker.shared };

    // ---- renderer systems -----------------------------------------------------------
    var R = PIXI.WebGLRenderer.prototype;
    var noop = function () {};
    function system(methods) { var o = {}; methods.forEach(function (m) { o[m] = noop; }); return o; }
    var Base = PIXI.WebGLRenderer;
    function Renderer(options) {
        Base.call(this, options);
        this.batch = system(['setObjectRenderer', 'flush', 'reset', 'start', 'stop', 'contextChange']);
        this.framebuffer = system(['forceStencil', 'bind', 'clear', 'reset', 'resize']);
        this.geometry = system(['bind', 'updateBuffers', 'draw', 'reset', 'unbind']);
        this.shader = system(['bind', 'reset', 'syncUniformGroup']);
        this.state = system(['set', 'reset', 'setBlendMode', 'setState', 'setDepthTest', 'setCullFace', 'setFrontFace', 'setOffset']);
        this.texture = system(['bind', 'unbind', 'reset', 'update', 'destroyTexture', 'contextChange']);
        this.renderTexture = system(['bind', 'clear', 'resize', 'reset']);
        this.mask = system(['push', 'pop']);
        this.stencil = system(['push', 'pop']);
        this.filter = system(['push', 'pop', 'applyFilter']);
        this.projection = { projectionMatrix: new PIXI.Matrix(), transform: null, update: noop };
        // Registered plugin classes are not instantiated: their GL work is
        // replaced by CrySirror implementations of the objects using them.
        for (var name in plugins) if (!this.plugins[name]) this.plugins[name] = { render: noop, flush: noop, start: noop, stop: noop, destroy: noop };
        this.options = options || {};
        this.runners = {};
    }
    Renderer.prototype = Object.create(R);
    Renderer.prototype.constructor = Renderer;
    // Rendering to the screen fills the view canvas at its current size
    // (RenderTextureSystem.bind(null)), whatever renderer.screen holds.
    Renderer.prototype.render = function (stage, renderTexture) {
        if (!renderTexture && this.view && this.view.width > 0 && this.view.height > 0) { this.width = this.view.width; this.height = this.view.height; }
        return R.render.apply(this, arguments);
    };
    var plugins = {};
    Renderer.registerPlugin = function (name, cls) { plugins[name] = cls; };
    Renderer.create = function (o) { return new Renderer(o); };
    PIXI.Renderer = Renderer;
    PIXI.AbstractRenderer = Renderer;
    PIXI.autoDetectRenderer = function (o) { return new Renderer(o); };
    PIXI.WebGLRenderer.registerPlugin = Renderer.registerPlugin;

    // ---- Application -----------------------------------------------------------------
    function Application(options) {
        options = options || {};
        this.stage = new PIXI.Container();
        this.renderer = new Renderer(options);
        this.ticker = new Ticker();
        this.ticker.add(this.render, this, UPDATE_PRIORITY.LOW);
        if (options.autoStart !== false) this.start();
    }
    Application.prototype.render = function () { this.renderer.render(this.stage); };
    Application.prototype.start = function () { this.ticker.start(); };
    Application.prototype.stop = function () { this.ticker.stop(); };
    Application.prototype.destroy = function () { this.stop(); };
    Application.prototype.resize = noop;
    Object.defineProperty(Application.prototype, 'view', { get: function () { return this.renderer.view; } });
    Object.defineProperty(Application.prototype, 'screen', { get: function () { return this.renderer.screen; } });
    PIXI.Application = Application;

    // ---- textures ---------------------------------------------------------------------
    var BT = PIXI.BaseTexture.prototype;
    Object.defineProperty(BT, 'valid', { get: function () { return this._csValid !== undefined ? this._csValid : this.hasLoaded && this.width > 0 && this.height > 0; }, set: function (v) { this._csValid = !!v; }, configurable: true });
    Object.defineProperty(BT, 'resource', { get: function () { return this.source ? { source: this.source, valid: true } : null; }, configurable: true });
    BT.setSize = function (w, h) { this.width = this.realWidth = w; this.height = this.realHeight = h; this.update(); return this; };
    BT.setRealSize = BT.setSize;
    BT.resize = function (w, h) { return this.setSize(w, h); };
    BT.setResource = function (r) { this.loadSource(r && r.source ? r.source : r); return this; };
    BT.setStyle = function (scaleMode) { if (scaleMode !== undefined) this.scaleMode = scaleMode; return this; };
    PIXI.BaseTexture.from = function (s, o) { return typeof s === 'string' ? PIXI.BaseTexture.fromImage(s, null, o && o.scaleMode) : new PIXI.BaseTexture(s, o && o.scaleMode); };
    PIXI.Texture.from = function (s) { return typeof s === 'string' ? PIXI.Texture.fromImage(s) : s instanceof PIXI.BaseTexture ? new PIXI.Texture(s) : PIXI.Texture.fromCanvas(s); };
    PIXI.Texture.fromURL = function (u) { return Promise.resolve(PIXI.Texture.fromImage(u)); };
    PIXI.Sprite.from = function (s) { return new PIXI.Sprite(PIXI.Texture.from(s)); };
    var RTcreate = PIXI.RenderTexture.create;
    PIXI.RenderTexture.create = function (o, h, s, r) { return typeof o === 'object' ? RTcreate(o.width, o.height, o.scaleMode, o.resolution) : RTcreate(o, h, s, r); };
    PIXI.TilingSprite = PIXI.extras.TilingSprite;
    PIXI.AnimatedSprite = PIXI.extras.AnimatedSprite;
    PIXI.BitmapText = PIXI.extras.BitmapText;

    // ---- filters, geometry and shaders (objects for code that builds them) ----------
    PIXI.ColorMatrixFilter = PIXI.filters.ColorMatrixFilter;
    PIXI.Filter.prototype.state = {};
    function Buffer(data, isStatic, isIndex) { this.data = data || new Float32Array(1); this.static = isStatic !== false; this.index = !!isIndex; }
    Buffer.prototype = { update: function (d) { if (d) this.data = d; }, dispose: noop, destroy: noop };
    Buffer.from = function (d) { return new Buffer(d); };
    PIXI.Buffer = Buffer;
    function Geometry() { this.buffers = []; this.attributes = {}; this.indexBuffer = null; }
    Geometry.prototype = {
        addAttribute: function (name, buffer, size, normalized, type, stride, start) { this.attributes[name] = { buffer: buffer, size: size, type: type, stride: stride, start: start }; if (buffer && this.buffers.indexOf(buffer) < 0) this.buffers.push(buffer); return this; },
        addIndex: function (b) { this.indexBuffer = b; return this; },
        getAttribute: function (n) { return this.attributes[n]; }, getIndex: function () { return this.indexBuffer; },
        destroy: noop, dispose: noop
    };
    PIXI.Geometry = Geometry;
    function Program(vertexSrc, fragmentSrc) { this.vertexSrc = vertexSrc; this.fragmentSrc = fragmentSrc; }
    Program.from = function (v, f) { return new Program(v, f); };
    PIXI.Program = Program;
    function Shader(program, uniforms) { this.program = program; this.uniforms = uniforms || {}; this.uniformGroup = { uniforms: this.uniforms }; }
    Shader.prototype.destroy = noop;
    Shader.from = function (v, f, u) { return new Shader(Program.from(v, f), u); };
    PIXI.Shader = Shader;
    function State() { this.blend = true; this.blendMode = 0; this.depthTest = false; this.culling = false; }
    State.for2d = function () { return new State(); };
    PIXI.State = State;
    function Mesh(geometry, shader, state, drawMode) { PIXI.Container.call(this); this.geometry = geometry; this.shader = shader; this.state = state || State.for2d(); this.drawMode = drawMode; }
    Mesh.prototype = Object.create(PIXI.Container.prototype);
    Mesh.prototype._render = function () { if (!reportedMesh) { reportedMesh = true; cs('log', 2, 'PIXI.Mesh with a custom shader is not drawn'); } };
    var reportedMesh = false;
    PIXI.Mesh = Mesh;
    function ObjectRenderer(renderer) { this.renderer = renderer; }
    ObjectRenderer.prototype = { start: noop, stop: noop, flush: noop, render: noop, destroy: noop, contextChange: noop };
    PIXI.ObjectRenderer = ObjectRenderer;
    PIXI.BatchRenderer = ObjectRenderer;
    PIXI.Batch = function () {};
    PIXI.TYPES = { UNSIGNED_BYTE: 5121, UNSIGNED_SHORT: 5123, UNSIGNED_SHORT_5_6_5: 33635, UNSIGNED_SHORT_4_4_4_4: 32819, UNSIGNED_SHORT_5_5_5_1: 32820, FLOAT: 5126, HALF_FLOAT: 36193 };
    PIXI.FORMATS = { RGBA: 6408, RGB: 6407, ALPHA: 6406, LUMINANCE: 6409 };
    PIXI.TARGETS = { TEXTURE_2D: 3553 };
    PIXI.MIPMAP_MODES = { OFF: 0, POW2: 1, ON: 2 };
    PIXI.ALPHA_MODES = { NPM: 0, UNPACK: 1, PMA: 2, NO_PREMULTIPLIED_ALPHA: 0, PREMULTIPLY_ON_UPLOAD: 1, PREMULTIPLIED_ALPHA: 2 };
    PIXI.utils.createIndicesForQuads = function (size) {
        var total = size * 6, out = new Uint16Array(total);
        for (var i = 0, j = 0; i < total; i += 6, j += 4) { out[i] = j; out[i + 1] = j + 1; out[i + 2] = j + 2; out[i + 3] = j; out[i + 4] = j + 2; out[i + 5] = j + 3; }
        return out;
    };
    PIXI.utils.isWebGLSupported = function () { return true; };
    PIXI.utils.skipHello = noop;
    PIXI.settings.GC_MAX_IDLE = 3600;
    PIXI.Loader = PIXI.loaders.Loader;
    PIXI.Loader.shared = PIXI.loader;
})(this);
