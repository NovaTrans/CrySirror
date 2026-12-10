// SPDX-License-Identifier: MPL-2.0
// CrySirror's PIXI: the display-object API of pixi.js 4 (and the pixi-tilemap
// and pixi-picture plugins) that RPG Maker MV scripts call. The renderer
// walks the tree and submits draw records; composition happens in the
// CrySirror layer presenter, not in this script.
(function (global) {
    'use strict';
    var cs = __cs;
    // Stand-ins for the replaced libraries (fpsmeter, iphone-inline-video).
    global.FPSMeter = function () {};
    global.FPSMeter.prototype = { tickStart: function () {}, tick: function () {}, show: function () {}, hide: function () {}, destroy: function () {}, pause: function () {}, resume: function () {} };
    global.makeVideoPlayableInline = function () {};
    var PIXI = global.PIXI = { VERSION: '4.5.4-crysirror' };
    PIXI.SCALE_MODES = { LINEAR: 0, NEAREST: 1, DEFAULT: 0 };
    PIXI.WRAP_MODES = { CLAMP: 0, REPEAT: 1, MIRRORED_REPEAT: 2 };
    PIXI.BLEND_MODES = { NORMAL: 0, ADD: 1, MULTIPLY: 2, SCREEN: 3, OVERLAY: 4, DARKEN: 5, LIGHTEN: 6, COLOR_DODGE: 7, COLOR_BURN: 8, HARD_LIGHT: 9, SOFT_LIGHT: 10, DIFFERENCE: 11, EXCLUSION: 12, HUE: 13, SATURATION: 14, COLOR: 15, LUMINOSITY: 16, NORMAL_NPM: 17, ADD_NPM: 18, SCREEN_NPM: 19, NONE: 20, SRC_OVER: 0, SUBTRACT: 28 };
    PIXI.RENDERER_TYPE = { UNKNOWN: 0, WEBGL: 1, CANVAS: 2 };
    PIXI.GC_MODES = { AUTO: 0, MANUAL: 1 };
    PIXI.DRAW_MODES = { POINTS: 0, LINES: 1, LINE_LOOP: 2, LINE_STRIP: 3, TRIANGLES: 4, TRIANGLE_STRIP: 5, TRIANGLE_FAN: 6 };
    PIXI.PRECISION = { LOW: 'lowp', MEDIUM: 'mediump', HIGH: 'highp' };
    PIXI.TEXT_GRADIENT = { LINEAR_VERTICAL: 0, LINEAR_HORIZONTAL: 1 };
    PIXI.SHAPES = { POLY: 0, RECT: 1, CIRC: 2, ELIP: 3, RREC: 4 };
    PIXI.settings = { SCALE_MODE: 0, WRAP_MODE: 0, RESOLUTION: 1, FILTER_RESOLUTION: 1, GC_MODE: 0, GC_MAX_IDLE: 3600, GC_MAX_CHECK_COUNT: 600, SPRITE_MAX_TEXTURES: 16, SPRITE_BATCH_SIZE: 4096, PRECISION_FRAGMENT: 'mediump', PRECISION_VERTEX: 'highp', RENDER_OPTIONS: {}, TARGET_FPMS: 0.06, UPLOADS_PER_FRAME: 4, CAN_UPLOAD_SAME_BUFFER: true };
    PIXI.dontSayHello = true;
    PIXI.glCore = { VertexArrayObject: { FORCE_NATIVE: false } };

    // ---- WebGL context ------------------------------------------------------------
    // Rendering goes through the layer renderer below; the context object
    // exists for capability checks and code that holds a reference (Effekseer
    // contexts, plugins). Its calls are not executed (reported once).
    var GL_CONSTANTS = { DEPTH_BUFFER_BIT: 256, STENCIL_BUFFER_BIT: 1024, COLOR_BUFFER_BIT: 16384, POINTS: 0, LINES: 1, LINE_LOOP: 2, LINE_STRIP: 3, TRIANGLES: 4, TRIANGLE_STRIP: 5, TRIANGLE_FAN: 6,
        ZERO: 0, ONE: 1, SRC_COLOR: 768, ONE_MINUS_SRC_COLOR: 769, SRC_ALPHA: 770, ONE_MINUS_SRC_ALPHA: 771, DST_ALPHA: 772, ONE_MINUS_DST_ALPHA: 773, DST_COLOR: 774, ONE_MINUS_DST_COLOR: 775,
        FUNC_ADD: 32774, BLEND: 3042, DEPTH_TEST: 2929, STENCIL_TEST: 2960, SCISSOR_TEST: 3089, CULL_FACE: 2884, NEVER: 512, LESS: 513, EQUAL: 514, LEQUAL: 515, GREATER: 516, NOTEQUAL: 517, GEQUAL: 518, ALWAYS: 519,
        KEEP: 7680, REPLACE: 7681, INCR: 7682, DECR: 7683, TEXTURE_2D: 3553, TEXTURE0: 33984, RGBA: 6408, RGB: 6407, UNSIGNED_BYTE: 5121, FLOAT: 5126, UNSIGNED_SHORT: 5123,
        ARRAY_BUFFER: 34962, ELEMENT_ARRAY_BUFFER: 34963, STATIC_DRAW: 35044, DYNAMIC_DRAW: 35048, FRAGMENT_SHADER: 35632, VERTEX_SHADER: 35633, COMPILE_STATUS: 35713, LINK_STATUS: 35714,
        TEXTURE_MAG_FILTER: 10240, TEXTURE_MIN_FILTER: 10241, TEXTURE_WRAP_S: 10242, TEXTURE_WRAP_T: 10243, NEAREST: 9728, LINEAR: 9729, CLAMP_TO_EDGE: 33071, REPEAT: 10497,
        FRAMEBUFFER: 36160, RENDERBUFFER: 36161, COLOR_ATTACHMENT0: 36064, DEPTH_ATTACHMENT: 36096, STENCIL_ATTACHMENT: 36128, DEPTH_STENCIL_ATTACHMENT: 33306, FRAMEBUFFER_COMPLETE: 36053,
        UNPACK_FLIP_Y_WEBGL: 37440, UNPACK_PREMULTIPLY_ALPHA_WEBGL: 37441, MAX_TEXTURE_SIZE: 3379, MAX_TEXTURE_IMAGE_UNITS: 34930, MAX_VERTEX_ATTRIBS: 34921, VIEWPORT: 2978, NO_ERROR: 0 };
    var glReported = false;
    global.__webglContext = function (canvas, type) {
        if (canvas._csGL) return canvas._csGL;
        var target = { canvas: canvas, drawingBufferWidth: canvas._w, drawingBufferHeight: canvas._h };
        for (var k in GL_CONSTANTS) target[k] = GL_CONSTANTS[k];
        // The viewport is recorded: Effekseer draws address it (MZ).
        target._csViewport = null;
        target.viewport = function (x, y, w, h) { target._csViewport = [x, y, w, h]; };
        target.getParameter = function (p) { return p === 3379 ? 8192 : p === 34930 ? 16 : p === 34921 ? 16 : p === 2978 ? (target._csViewport || [0, 0, canvas._w, canvas._h]).slice() : null; };
        target.getExtension = function () { return {}; };
        target.getSupportedExtensions = function () { return []; };
        target.getContextAttributes = function () { return { alpha: true, antialias: false, depth: true, stencil: true, premultipliedAlpha: true, preserveDrawingBuffer: false }; };
        target.isContextLost = function () { return false; };
        target.getShaderParameter = target.getProgramParameter = function () { return true; };
        target.getError = function () { return 0; };
        target.checkFramebufferStatus = function () { return 36053; };
        canvas._csGL = new Proxy(target, { get: function (t, k) {
            if (k in t) return t[k];
            if (typeof k !== 'string') return undefined;
            return function () { if (!glReported) { glReported = true; cs('log', 2, 'direct WebGL calls are not executed (first: ' + k + ')'); } return null; };
        } });
        return canvas._csGL;
    };
    global.WebGLRenderingContext = global.WebGL2RenderingContext = function () {};

    // ---- utils ------------------------------------------------------------------
    var uid = 0;
    function EventEmitter() { this._events = {}; }
    EventEmitter.prototype.on = EventEmitter.prototype.addListener = function (e, fn, ctx) { (this._events[e] = this._events[e] || []).push({ fn: fn, ctx: ctx, once: false }); return this; };
    EventEmitter.prototype.once = function (e, fn, ctx) { (this._events[e] = this._events[e] || []).push({ fn: fn, ctx: ctx, once: true }); return this; };
    EventEmitter.prototype.off = EventEmitter.prototype.removeListener = function (e, fn) { var l = this._events && this._events[e]; if (l) this._events[e] = fn ? l.filter(function (x) { return x.fn !== fn; }) : []; return this; };
    EventEmitter.prototype.removeAllListeners = function (e) { if (e) delete this._events[e]; else this._events = {}; return this; };
    EventEmitter.prototype.emit = function (e) {
        var l = this._events && this._events[e];
        if (!l || !l.length) return false;
        var args = Array.prototype.slice.call(arguments, 1);
        l.slice().forEach(function (x) { if (x.once) this.off(e, x.fn); x.fn.apply(x.ctx || this, args); }, this);
        return true;
    };
    EventEmitter.prototype.listeners = function (e) { return (this._events[e] || []).map(function (x) { return x.fn; }); };
    PIXI.utils = {
        EventEmitter: EventEmitter,
        uid: function () { return ++uid; },
        hex2rgb: function (h, out) { out = out || []; out[0] = ((h >> 16) & 255) / 255; out[1] = ((h >> 8) & 255) / 255; out[2] = (h & 255) / 255; return out; },
        hex2string: function (h) { h = h.toString(16); return '#' + '000000'.substr(0, 6 - h.length) + h; },
        rgb2hex: function (r) { return ((r[0] * 255) << 16) + ((r[1] * 255) << 8) + (r[2] * 255 | 0); },
        isWebGLSupported: function () { return true; },
        sayHello: function () {}, skipHello: function () {},
        TextureCache: {}, BaseTextureCache: {},
        getResolutionOfUrl: function () { return 1; },
        sign: function (n) { return n === 0 ? 0 : n < 0 ? -1 : 1; },
        removeItems: function (arr, start, n) { arr.splice(start, n); },
        premultiplyTint: function (t) { return t; },
        destroyTextureCache: function () {}, clearTextureCache: function () {},
        isMobile: { any: false, apple: { device: false }, android: { device: false } }
    };
    PIXI.ticker = { shared: { add: function () {}, remove: function () {}, start: function () {}, stop: function () {}, autoStart: false }, Ticker: function () { this.add = function () {}; this.start = function () {}; this.stop = function () {}; } };

    // ---- math --------------------------------------------------------------------
    function Point(x, y) { this.x = x || 0; this.y = y || 0; }
    Point.prototype.clone = function () { return new Point(this.x, this.y); };
    Point.prototype.copy = function (p) { this.set(p.x, p.y); };
    Point.prototype.equals = function (p) { return p.x === this.x && p.y === this.y; };
    Point.prototype.set = function (x, y) { this.x = x || 0; this.y = y !== undefined ? y : this.x; };
    PIXI.Point = Point;
    function ObservablePoint(cb, scope, x, y) { this._x = x || 0; this._y = y || 0; this.cb = cb; this.scope = scope; }
    ObservablePoint.prototype.set = function (x, y) { var _x = x || 0, _y = y !== undefined ? y : _x; if (this._x !== _x || this._y !== _y) { this._x = _x; this._y = _y; this.cb.call(this.scope); } };
    ObservablePoint.prototype.copy = function (p) { this.set(p.x, p.y); };
    ObservablePoint.prototype.clone = function () { return new ObservablePoint(this.cb, this.scope, this._x, this._y); };
    Object.defineProperty(ObservablePoint.prototype, 'x', { get: function () { return this._x; }, set: function (v) { if (this._x !== v) { this._x = v; this.cb.call(this.scope); } } });
    Object.defineProperty(ObservablePoint.prototype, 'y', { get: function () { return this._y; }, set: function (v) { if (this._y !== v) { this._y = v; this.cb.call(this.scope); } } });
    PIXI.ObservablePoint = ObservablePoint;
    function Rectangle(x, y, w, h) { this.x = x || 0; this.y = y || 0; this.width = w || 0; this.height = h || 0; this.type = 1; }
    Rectangle.prototype.clone = function () { return new Rectangle(this.x, this.y, this.width, this.height); };
    Rectangle.prototype.copy = function (r) { this.x = r.x; this.y = r.y; this.width = r.width; this.height = r.height; return this; };
    Rectangle.prototype.contains = function (x, y) { return x >= this.x && x < this.x + this.width && y >= this.y && y < this.y + this.height; };
    Rectangle.prototype.pad = function (px, py) { py = py === undefined ? px : py; this.x -= px; this.y -= py; this.width += px * 2; this.height += py * 2; };
    Rectangle.prototype.fit = function (r) { if (this.x < r.x) { this.width += this.x - r.x; this.x = r.x; } if (this.y < r.y) { this.height += this.y - r.y; this.y = r.y; } if (this.x + this.width > r.x + r.width) this.width = r.width - this.x; if (this.y + this.height > r.y + r.height) this.height = r.height - this.y; };
    Rectangle.prototype.enlarge = function (r) { var x1 = Math.min(this.x, r.x), x2 = Math.max(this.x + this.width, r.x + r.width), y1 = Math.min(this.y, r.y), y2 = Math.max(this.y + this.height, r.y + r.height); this.x = x1; this.width = x2 - x1; this.y = y1; this.height = y2 - y1; };
    Object.defineProperty(Rectangle.prototype, 'left', { get: function () { return this.x; } });
    Object.defineProperty(Rectangle.prototype, 'right', { get: function () { return this.x + this.width; } });
    Object.defineProperty(Rectangle.prototype, 'top', { get: function () { return this.y; } });
    Object.defineProperty(Rectangle.prototype, 'bottom', { get: function () { return this.y + this.height; } });
    Rectangle.EMPTY = new Rectangle(0, 0, 0, 0);
    PIXI.Rectangle = Rectangle;
    PIXI.Circle = function (x, y, r) { this.x = x; this.y = y; this.radius = r; this.type = 2; };
    PIXI.Polygon = function (pts) { this.points = Array.isArray(pts) ? pts : Array.prototype.slice.call(arguments); this.type = 0; };
    PIXI.RoundedRectangle = function (x, y, w, h, r) { Rectangle.call(this, x, y, w, h); this.radius = r; this.type = 4; };
    PIXI.RoundedRectangle.prototype = Object.create(Rectangle.prototype);
    PIXI.Ellipse = function (x, y, w, h) { this.x = x; this.y = y; this.width = w; this.height = h; this.type = 3; };

    function Matrix(a, b, c, d, tx, ty) { this.a = a === undefined ? 1 : a; this.b = b || 0; this.c = c || 0; this.d = d === undefined ? 1 : d; this.tx = tx || 0; this.ty = ty || 0; }
    var M = Matrix.prototype;
    M.set = function (a, b, c, d, tx, ty) { this.a = a; this.b = b; this.c = c; this.d = d; this.tx = tx; this.ty = ty; return this; };
    M.identity = function () { return this.set(1, 0, 0, 1, 0, 0); };
    M.clone = function () { return new Matrix(this.a, this.b, this.c, this.d, this.tx, this.ty); };
    M.copy = function (m) { m.set(this.a, this.b, this.c, this.d, this.tx, this.ty); return m; };
    M.apply = function (p, out) { out = out || new Point(); var x = p.x, y = p.y; out.x = this.a * x + this.c * y + this.tx; out.y = this.b * x + this.d * y + this.ty; return out; };
    M.applyInverse = function (p, out) { out = out || new Point(); var id = 1 / (this.a * this.d - this.c * this.b), x = p.x, y = p.y; out.x = this.d * id * x - this.c * id * y + (this.ty * this.c - this.tx * this.d) * id; out.y = this.a * id * y - this.b * id * x + (-this.ty * this.a + this.tx * this.b) * id; return out; };
    M.translate = function (x, y) { this.tx += x; this.ty += y; return this; };
    M.scale = function (x, y) { this.a *= x; this.d *= y; this.c *= x; this.b *= y; this.tx *= x; this.ty *= y; return this; };
    M.rotate = function (r) { var cos = Math.cos(r), sin = Math.sin(r), a = this.a, c = this.c, tx = this.tx; this.a = a * cos - this.b * sin; this.b = a * sin + this.b * cos; this.c = c * cos - this.d * sin; this.d = c * sin + this.d * cos; this.tx = tx * cos - this.ty * sin; this.ty = tx * sin + this.ty * cos; return this; };
    M.append = function (m) { var a1 = this.a, b1 = this.b, c1 = this.c, d1 = this.d; this.a = m.a * a1 + m.b * c1; this.b = m.a * b1 + m.b * d1; this.c = m.c * a1 + m.d * c1; this.d = m.c * b1 + m.d * d1; this.tx = m.tx * a1 + m.ty * c1 + this.tx; this.ty = m.tx * b1 + m.ty * d1 + this.ty; return this; };
    M.prepend = function (m) { var tx1 = this.tx; if (m.a !== 1 || m.b !== 0 || m.c !== 0 || m.d !== 1) { var a1 = this.a, c1 = this.c; this.a = a1 * m.a + this.b * m.c; this.b = a1 * m.b + this.b * m.d; this.c = c1 * m.a + this.d * m.c; this.d = c1 * m.b + this.d * m.d; } this.tx = tx1 * m.a + this.ty * m.c + m.tx; this.ty = tx1 * m.b + this.ty * m.d + m.ty; return this; };
    M.invert = function () { var a1 = this.a, b1 = this.b, c1 = this.c, d1 = this.d, tx1 = this.tx, n = a1 * d1 - b1 * c1; this.a = d1 / n; this.b = -b1 / n; this.c = -c1 / n; this.d = a1 / n; this.tx = (c1 * this.ty - d1 * tx1) / n; this.ty = -(a1 * this.ty - b1 * tx1) / n; return this; };
    M.setTransform = function (x, y, px, py, sx, sy, rotation, skx, sky) { var sr = Math.sin(rotation), cr = Math.cos(rotation), cy = Math.cos(sky), sy_ = Math.sin(sky), nsx = -Math.sin(skx), cx = Math.cos(skx); this.a = cr * cy * sx; this.b = sr * cy * sx; this.c = -(sr * cx) * sy + 0 * nsx; this.d = cr * cx * sy; this.tx = x - (px * this.a + py * this.c); this.ty = y - (px * this.b + py * this.d); return this; };
    M.toArray = function () { return new Float32Array([this.a, this.c, this.tx, this.b, this.d, this.ty, 0, 0, 1]); };
    M.fromArray = function (a) { this.set(a[0], a[1], a[3], a[4], a[2], a[5]); };
    Matrix.IDENTITY = new Matrix();
    Matrix.TEMP_MATRIX = new Matrix();
    PIXI.Matrix = Matrix;

    function Transform() {
        this.worldTransform = new Matrix();
        this.localTransform = new Matrix();
        this.position = new ObservablePoint(this.onChange, this, 0, 0);
        this.scale = new ObservablePoint(this.onChange, this, 1, 1);
        this.pivot = new ObservablePoint(this.onChange, this, 0, 0);
        this.skew = new ObservablePoint(this.onChange, this, 0, 0);
        this._rotation = 0;
        this._localID = 0;
    }
    Transform.prototype.onChange = function () { this._localID++; };
    Transform.prototype.updateLocalTransform = function () {
        var lt = this.localTransform, cr = Math.cos(this._rotation + this.skew._y), sr = Math.sin(this._rotation + this.skew._y), cx = -Math.sin(this._rotation - this.skew._x), sx = Math.cos(this._rotation - this.skew._x);
        lt.a = cr * this.scale._x; lt.b = sr * this.scale._x; lt.c = cx * this.scale._y; lt.d = sx * this.scale._y;
        lt.tx = this.position._x - (this.pivot._x * lt.a + this.pivot._y * lt.c);
        lt.ty = this.position._y - (this.pivot._x * lt.b + this.pivot._y * lt.d);
    };
    Transform.prototype.updateTransform = function (parent) {
        this.updateLocalTransform();
        var lt = this.localTransform, pt = parent.worldTransform, wt = this.worldTransform;
        wt.a = lt.a * pt.a + lt.b * pt.c; wt.b = lt.a * pt.b + lt.b * pt.d; wt.c = lt.c * pt.a + lt.d * pt.c; wt.d = lt.c * pt.b + lt.d * pt.d;
        wt.tx = lt.tx * pt.a + lt.ty * pt.c + pt.tx; wt.ty = lt.tx * pt.b + lt.ty * pt.d + pt.ty;
    };
    Transform.prototype.setFromMatrix = function () {};
    Object.defineProperty(Transform.prototype, 'rotation', { get: function () { return this._rotation; }, set: function (v) { this._rotation = v; } });
    PIXI.Transform = PIXI.TransformStatic = Transform;

    // ---- display objects -------------------------------------------------------
    function DisplayObject() {
        EventEmitter.call(this);
        this.transform = new Transform();
        this.alpha = 1; this.visible = true; this.renderable = true; this.parent = null; this.worldAlpha = 1;
        this.filterArea = null; this._filters = null; this._enabledFilters = null; this._mask = null; this._bounds = new Rectangle();
        this.interactive = false; this.buttonMode = false; this._destroyed = false;
        this.tempDisplayObjectParent = null;
    }
    var DO = DisplayObject.prototype = Object.create(EventEmitter.prototype);
    DO.constructor = DisplayObject;
    DO.updateTransform = function () { this.transform.updateTransform(this.parent ? this.parent.transform : ROOT); this.worldAlpha = this.alpha * (this.parent ? this.parent.worldAlpha : 1); };
    DO._recursivePostUpdateTransform = function () { if (this.parent) { this.parent._recursivePostUpdateTransform(); this.transform.updateTransform(this.parent.transform); } else this.transform.updateTransform(ROOT); };
    DO.getBounds = function () { var w = this.transform.worldTransform; var lb = this.getLocalBounds ? this.getLocalBounds() : new Rectangle(); return new Rectangle(w.tx + lb.x * w.a, w.ty + lb.y * w.d, lb.width * w.a, lb.height * w.d); };
    DO.getLocalBounds = function () { return new Rectangle(0, 0, this.width || 0, this.height || 0); };
    DO.toGlobal = function (p, out) { this._recursivePostUpdateTransform(); return this.worldTransform.apply(p, out); };
    DO.toLocal = function (p, from, out) { if (from) p = from.toGlobal(p); this._recursivePostUpdateTransform(); return this.worldTransform.applyInverse(p, out); };
    DO.setParent = function (c) { c.addChild(this); return c; };
    DO.setTransform = function (x, y, sx, sy, r, skx, sky, px, py) { this.position.set(x || 0, y || 0); this.scale.set(sx || 1, sy || 1); this.rotation = r || 0; this.skew.set(skx || 0, sky || 0); this.pivot.set(px || 0, py || 0); return this; };
    DO.destroy = function () { this.removeAllListeners(); if (this.parent) this.parent.removeChild(this); this._destroyed = true; };
    DO.renderWebGL = DO.renderCanvas = function () {};
    function prop(name, get, set) { Object.defineProperty(DO, name, { get: get, set: set, configurable: true }); }
    prop('x', function () { return this.transform.position._x; }, function (v) { this.transform.position.x = v; });
    prop('y', function () { return this.transform.position._y; }, function (v) { this.transform.position.y = v; });
    prop('position', function () { return this.transform.position; }, function (v) { this.transform.position.copy(v); });
    prop('scale', function () { return this.transform.scale; }, function (v) { this.transform.scale.copy(v); });
    prop('pivot', function () { return this.transform.pivot; }, function (v) { this.transform.pivot.copy(v); });
    prop('skew', function () { return this.transform.skew; }, function (v) { this.transform.skew.copy(v); });
    prop('rotation', function () { return this.transform.rotation; }, function (v) { this.transform.rotation = v; });
    prop('worldTransform', function () { return this.transform.worldTransform; });
    prop('localTransform', function () { return this.transform.localTransform; });
    prop('worldVisible', function () { var o = this; do { if (!o.visible) return false; o = o.parent; } while (o); return true; });
    prop('mask', function () { return this._mask; }, function (v) { this._mask = v; if (v) v.renderable = false; });
    prop('filters', function () { return this._filters && this._filters.slice(); }, function (v) { this._filters = v && v.slice(); });
    PIXI.DisplayObject = DisplayObject;
    var ROOT = new Transform();

    function Container() { DisplayObject.call(this); this.children = []; }
    var C = Container.prototype = Object.create(DO);
    C.constructor = Container;
    C.onChildrenChange = function () {};
    C.addChild = function (child) {
        if (arguments.length > 1) { for (var i = 0; i < arguments.length; i++) this.addChild(arguments[i]); return arguments[0]; }
        if (child.parent) child.parent.removeChild(child);
        child.parent = this; child.transform._parentID = -1;
        this.children.push(child);
        this.onChildrenChange(this.children.length - 1);
        child.emit('added', this);
        return child;
    };
    C.addChildAt = function (child, index) {
        if (child.parent) child.parent.removeChild(child);
        child.parent = this;
        this.children.splice(index, 0, child);
        this.onChildrenChange(index);
        child.emit('added', this);
        return child;
    };
    C.swapChildren = function (a, b) { var i = this.getChildIndex(a), j = this.getChildIndex(b); this.children[i] = b; this.children[j] = a; };
    C.getChildIndex = function (c) { return this.children.indexOf(c); };
    C.setChildIndex = function (c, i) { var k = this.children.indexOf(c); this.children.splice(k, 1); this.children.splice(i, 0, c); };
    C.getChildAt = function (i) { return this.children[i]; };
    C.removeChild = function (child) {
        if (arguments.length > 1) { for (var i = 0; i < arguments.length; i++) this.removeChild(arguments[i]); return arguments[0]; }
        var k = this.children.indexOf(child);
        if (k < 0) return null;
        child.parent = null;
        this.children.splice(k, 1);
        this.onChildrenChange(k);
        child.emit('removed', this);
        return child;
    };
    C.removeChildAt = function (i) { var c = this.children[i]; return c ? this.removeChild(c) : null; };
    C.removeChildren = function (begin, end) {
        begin = begin || 0; end = end === undefined ? this.children.length : end;
        var removed = this.children.splice(begin, end - begin);
        removed.forEach(function (c) { c.parent = null; c.emit('removed', this); }, this);
        if (removed.length) this.onChildrenChange(begin);
        return removed;
    };
    C.updateTransform = function () {
        this.transform.updateTransform(this.parent ? this.parent.transform : ROOT);
        this.worldAlpha = this.alpha * (this.parent ? this.parent.worldAlpha : 1);
        for (var i = 0, n = this.children.length; i < n; i++) { var c = this.children[i]; if (c.visible) c.updateTransform(); }
    };
    C.containerUpdateTransform = C.updateTransform;
    C.calculateBounds = function () {};
    C.getLocalBounds = function () {
        var r = null;
        this.children.forEach(function (c) { if (!c.visible) return; var b = c.getLocalBounds(); b = new Rectangle(b.x + c.x, b.y + c.y, b.width * c.scale.x, b.height * c.scale.y); if (r) r.enlarge(b); else r = b; });
        return r || new Rectangle();
    };
    C.renderWebGL = function (renderer) {
        if (!this.visible || this.worldAlpha <= 0 || !this.renderable) return;
        if (renderer._filtered(this)) return;
        this._renderContents(renderer);
    };
    C._renderContents = function (renderer) {
        var masked = renderer._pushMask(this);
        this._renderWebGL(renderer);
        for (var i = 0, n = this.children.length; i < n; i++) this.children[i].renderWebGL(renderer);
        if (masked) renderer._popMask();
    };
    C.renderCanvas = C.renderWebGL;
    C._renderWebGL = C._renderCanvas = function () {};
    C.destroy = function (opts) {
        DO.destroy.call(this);
        var destroyChildren = typeof opts === 'boolean' ? opts : opts && opts.children;
        var old = this.removeChildren(0, this.children.length);
        if (destroyChildren) old.forEach(function (c) { c.destroy(opts); });
    };
    Object.defineProperty(C, 'width', { get: function () { return this.scale.x * this.getLocalBounds().width; }, set: function (v) { var w = this.getLocalBounds().width; this.scale.x = w ? v / w : 1; this._width = v; }, configurable: true });
    Object.defineProperty(C, 'height', { get: function () { return this.scale.y * this.getLocalBounds().height; }, set: function (v) { var h = this.getLocalBounds().height; this.scale.y = h ? v / h : 1; this._height = v; }, configurable: true });
    PIXI.Container = Container;
    PIXI.ParticleContainer = Container;

    // ---- textures ----------------------------------------------------------------
    function BaseTexture(source, scaleMode, resolution) {
        EventEmitter.call(this);
        this.uid = ++uid;
        this.resolution = resolution || 1;
        this.width = 100; this.height = 100; this.realWidth = 100; this.realHeight = 100;
        this.scaleMode = scaleMode !== undefined ? scaleMode : PIXI.settings.SCALE_MODE;
        this.wrapMode = 0; this.mipmap = false; this.premultipliedAlpha = true;
        this.hasLoaded = false; this.isLoading = false; this.source = null; this.imageUrl = null;
        this._glTextures = {}; this.textureCacheIds = [];
        if (source) this.loadSource(source);
    }
    var BT = BaseTexture.prototype = Object.create(EventEmitter.prototype);
    BT.constructor = BaseTexture;
    BT.loadSource = function (source) {
        this.source = source;
        if ((source.width || source._w) && (source.height || source._h)) this._sourceLoaded();
        else if (source.addEventListener) { var self = this; source.addEventListener('load', function () { self._sourceLoaded(); self.emit('loaded', self); }); }
    };
    BT._sourceLoaded = function () {
        var s = this.source;
        this.realWidth = s.naturalWidth || s.width || s._w || 0; this.realHeight = s.naturalHeight || s.height || s._h || 0;
        this.width = this.realWidth / this.resolution; this.height = this.realHeight / this.resolution;
        this.hasLoaded = true;
    };
    BT.update = function () { if (this.source) this._sourceLoaded(); this.emit('update', this); };
    BT.destroy = function () { this.source = null; this.emit('dispose', this); };
    BT.dispose = function () { this.emit('dispose', this); };
    BT.updateSourceImage = function () {};
    BaseTexture.fromCanvas = function (canvas, scaleMode) { return new BaseTexture(canvas, scaleMode); };
    BaseTexture.fromImage = function (url, co, scaleMode) { var img = new Image(); var bt = new BaseTexture(img, scaleMode); img.src = url; bt.imageUrl = url; return bt; };
    BaseTexture.from = function (s, scaleMode) { return typeof s === 'string' ? BaseTexture.fromImage(s, null, scaleMode) : new BaseTexture(s, scaleMode); };
    BaseTexture.addToCache = BaseTexture.removeFromCache = function () {};
    PIXI.BaseTexture = BaseTexture;

    function Texture(baseTexture, frame, orig, trim, rotate) {
        EventEmitter.call(this);
        this.noFrame = !frame;
        if (!frame) frame = new Rectangle(0, 0, 1, 1);
        if (baseTexture instanceof Texture) baseTexture = baseTexture.baseTexture;
        this.baseTexture = baseTexture;
        this._frame = frame;
        this.trim = trim || null;
        this.valid = false;
        this.requiresUpdate = false;
        this._uvs = null;
        this.orig = orig || frame;
        this._rotate = +(rotate || 0);
        this._updateID = 0;
        this.textureCacheIds = [];
        if (baseTexture.hasLoaded) {
            if (this.noFrame) { frame = new Rectangle(0, 0, baseTexture.width, baseTexture.height); baseTexture.on('update', this.onBaseTextureUpdated, this); }
            this.frame = frame;
        } else baseTexture.once('loaded', this.onBaseTextureLoaded, this);
    }
    var T = Texture.prototype = Object.create(EventEmitter.prototype);
    T.constructor = Texture;
    T.update = function () { this.baseTexture.update(); };
    T.onBaseTextureLoaded = function (bt) { this._updateID++; if (this.noFrame) this.frame = new Rectangle(0, 0, bt.width, bt.height); else this.frame = this._frame; this.baseTexture.on('update', this.onBaseTextureUpdated, this); this.emit('update', this); };
    T.onBaseTextureUpdated = function (bt) { this._updateID++; if (this.noFrame) { this._frame.width = bt.width; this._frame.height = bt.height; this.orig = this._frame; } this.emit('update', this); };
    T.destroy = function (destroyBase) { if (this.baseTexture && destroyBase) this.baseTexture.destroy(); if (this.baseTexture) this.baseTexture.off('update', this.onBaseTextureUpdated); this.valid = false; };
    T.clone = function () { return new Texture(this.baseTexture, this.frame, this.orig, this.trim, this.rotate); };
    T._updateUvs = function () {};
    Object.defineProperty(T, 'frame', { get: function () { return this._frame; }, set: function (f) { this._frame = f; this.noFrame = false; this.valid = f && f.width && f.height && this.baseTexture.hasLoaded; if (!this.trim && !this.rotate) this.orig = f; this._updateID++; } });
    Object.defineProperty(T, 'rotate', { get: function () { return this._rotate; }, set: function (v) { this._rotate = v; } });
    Object.defineProperty(T, 'width', { get: function () { return this.orig.width; } });
    Object.defineProperty(T, 'height', { get: function () { return this.orig.height; } });
    Texture.fromCanvas = function (c, scaleMode) { return new Texture(BaseTexture.fromCanvas(c, scaleMode)); };
    Texture.fromImage = function (url, co, scaleMode) { return new Texture(BaseTexture.fromImage(url, co, scaleMode)); };
    Texture.from = function (s) { return typeof s === 'string' ? Texture.fromImage(s) : s instanceof BaseTexture ? new Texture(s) : Texture.fromCanvas(s); };
    Texture.fromFrame = function (id) { return PIXI.utils.TextureCache[id] || Texture.EMPTY; };
    Texture.addToCache = Texture.removeFromCache = function () {};
    Texture.EMPTY = new Texture(new BaseTexture());
    Texture.EMPTY.baseTexture.hasLoaded = false;
    Texture.WHITE = (function () { var c = document.createElement('canvas'); c.width = 10; c.height = 10; var x = c.getContext('2d'); x.fillStyle = 'white'; x.fillRect(0, 0, 10, 10); return Texture.fromCanvas(c); })();
    PIXI.Texture = Texture;

    function BaseRenderTexture(w, h, scaleMode, resolution) {
        BaseTexture.call(this, null, scaleMode, resolution);
        this.width = this.realWidth = Math.ceil(w || 100); this.height = this.realHeight = Math.ceil(h || 100);
        this.hasLoaded = true; this.valid = true;
        this._csCanvas = null;
    }
    BaseRenderTexture.prototype = Object.create(BT);
    BaseRenderTexture.prototype.resize = function (w, h) { this.width = this.realWidth = Math.ceil(w); this.height = this.realHeight = Math.ceil(h); };
    BaseRenderTexture.prototype.destroy = function () { if (this._csCanvas) cs('free', 0, this._csCanvas); this._csCanvas = null; };
    function RenderTexture(base, frame) {
        if (!(base instanceof BaseRenderTexture)) base = new BaseRenderTexture(arguments[0], arguments[1], arguments[2], arguments[3]);
        Texture.call(this, base, frame || new Rectangle(0, 0, base.width, base.height));
        this.valid = true;
    }
    RenderTexture.prototype = Object.create(T);
    RenderTexture.prototype.resize = function (w, h) { this.baseTexture.resize(w, h); this.frame = new Rectangle(0, 0, w, h); };
    RenderTexture.create = function (w, h, scaleMode, resolution) { return new RenderTexture(new BaseRenderTexture(w, h, scaleMode, resolution)); };
    PIXI.RenderTexture = RenderTexture;
    PIXI.BaseRenderTexture = BaseRenderTexture;

    // ---- sprites -------------------------------------------------------------------
    function Sprite(texture) {
        Container.call(this);
        this._anchor = new ObservablePoint(function () {}, this, 0, 0);
        this._texture = null; this._width = 0; this._height = 0; this._tint = 0xffffff;
        this.blendMode = 0; this.shader = null; this.cachedTint = 0xffffff; this.pluginName = 'sprite';
        this.texture = texture || Texture.EMPTY;
    }
    var S = Sprite.prototype = Object.create(C);
    S.constructor = Sprite;
    S._onTextureUpdate = function () { if (this._width) this.scale.x = PIXI.utils.sign(this.scale.x) * this._width / this._texture.orig.width; if (this._height) this.scale.y = PIXI.utils.sign(this.scale.y) * this._height / this._texture.orig.height; };
    S.calculateVertices = function () {};
    S.calculateTrimmedVertices = function () {};
    S._renderWebGL = function (renderer) { renderer.plugins[this.pluginName] ? renderer.plugins[this.pluginName].render(this) : renderer.plugins.sprite.render(this); };
    S._renderCanvas = S._renderWebGL;
    S.getLocalBounds = function () { var o = this._texture.orig; return new Rectangle(-o.width * this._anchor._x, -o.height * this._anchor._y, o.width, o.height); };
    S.containsPoint = function (p) { var t = this.worldTransform.applyInverse(p); var b = this.getLocalBounds(); return b.contains(t.x, t.y); };
    S.destroy = function (opts) { Container.prototype.destroy.call(this, opts); this._texture = null; };
    Object.defineProperty(S, 'texture', { get: function () { return this._texture; }, set: function (v) { if (this._texture === v) return; this._texture = v || Texture.EMPTY; this.cachedTint = 0xffffff; if (v && v.baseTexture && v.baseTexture.hasLoaded) this._onTextureUpdate(); else if (v) v.once('update', this._onTextureUpdate, this); } });
    Object.defineProperty(S, 'anchor', { get: function () { return this._anchor; }, set: function (v) { this._anchor.copy(v); } });
    Object.defineProperty(S, 'tint', { get: function () { return this._tint; }, set: function (v) { this._tint = v; } });
    Object.defineProperty(S, 'width', { get: function () { return Math.abs(this.scale.x) * this._texture.orig.width; }, set: function (v) { var s = PIXI.utils.sign(this.scale.x) || 1; this.scale.x = s * v / this._texture.orig.width; this._width = v; }, configurable: true });
    Object.defineProperty(S, 'height', { get: function () { return Math.abs(this.scale.y) * this._texture.orig.height; }, set: function (v) { var s = PIXI.utils.sign(this.scale.y) || 1; this.scale.y = s * v / this._texture.orig.height; this._height = v; }, configurable: true });
    Sprite.from = function (s) { return new Sprite(Texture.from(s)); };
    Sprite.fromImage = function (url) { return new Sprite(Texture.fromImage(url)); };
    Sprite.fromFrame = function (id) { return new Sprite(Texture.fromFrame(id)); };
    S._csOwnBounds = function () { return this.getLocalBounds(); };
    PIXI.Sprite = Sprite;

    function TilingSprite(texture, w, h) {
        Sprite.call(this, texture);
        this.tileTransform = new Transform();
        this._width = w || 100; this._height = h || 100;
        this.uvTransform = { update: function () {} };
        this.pluginName = 'tilingSprite';
        this.uvRespectAnchor = false;
    }
    var TS = TilingSprite.prototype = Object.create(S);
    TS.constructor = TilingSprite;
    Object.defineProperty(TS, 'tilePosition', { get: function () { return this.tileTransform.position; }, set: function (v) { this.tileTransform.position.copy(v); } });
    Object.defineProperty(TS, 'tileScale', { get: function () { return this.tileTransform.scale; }, set: function (v) { this.tileTransform.scale.copy(v); } });
    Object.defineProperty(TS, 'width', { get: function () { return this._width; }, set: function (v) { this._width = v; }, configurable: true });
    Object.defineProperty(TS, 'height', { get: function () { return this._height; }, set: function (v) { this._height = v; }, configurable: true });
    TS._onTextureUpdate = function () {};
    TS.getLocalBounds = function () { return new Rectangle(-this._width * this._anchor._x, -this._height * this._anchor._y, this._width, this._height); };
    TS.generateTilingTexture = function () {};
    TS._renderWebGL = function (renderer) { renderer.plugins.tilingSprite.render(this); };
    TS._renderCanvas = TS._renderWebGL;
    PIXI.extras = { TilingSprite: TilingSprite };
    PIXI.TilingSprite = TilingSprite;

    // Graphics record shapes with their fill and line style; rectangle-only
    // fills draw as solid layers, anything else is rasterized by the shared
    // Canvas 2D into an image when it changes.
    function Graphics() {
        Container.call(this);
        this.fillAlpha = 1; this.lineWidth = 0; this.lineColor = 0; this.lineAlpha = 1; this.tint = 0xffffff; this.blendMode = 0;
        this._fill = null; this.graphicsData = []; this.boundsPadding = 0; this.isMask = false; this._path = null; this._csDirty = 1;
    }
    var G = Graphics.prototype = Object.create(C);
    G.constructor = Graphics;
    function lineOf(g) { return g.lineWidth > 0 && g.lineAlpha > 0 ? { w: g.lineWidth, color: g.lineColor, alpha: g.lineAlpha } : null; }
    G._add = function (shape) { this._path = null; this.graphicsData.push({ shape: shape, fill: this._fill, line: lineOf(this) }); this._csDirty++; return this; };
    G.beginFill = function (color, alpha) { this._path = null; this._fill = { color: color || 0, alpha: alpha === undefined ? 1 : alpha }; this.fillAlpha = this._fill.alpha; return this; };
    G.beginTextureFill = function (o) { return this.beginFill(o && o.color !== undefined ? o.color : 0xffffff, o && o.alpha !== undefined ? o.alpha : 1); };
    G.endFill = function () { this._path = null; this._fill = null; return this; };
    G.lineStyle = function (w, color, alpha) {
        if (w && typeof w === 'object') { var o = w; w = o.width; color = o.color; alpha = o.alpha; }
        this._path = null; this.lineWidth = w || 0; this.lineColor = color || 0; this.lineAlpha = alpha === undefined ? 1 : alpha; return this;
    };
    G.lineTextureStyle = G.lineStyle;
    G.drawRect = function (x, y, w, h) { return this._add({ type: 'rect', x: x, y: y, w: w, h: h }); };
    G.drawRoundedRect = function (x, y, w, h, r) { return this._add({ type: 'rrect', x: x, y: y, w: w, h: h, r: Math.max(0, Math.min(r || 0, Math.min(Math.abs(w), Math.abs(h)) / 2)) }); };
    G.drawCircle = function (x, y, r) { return this._add({ type: 'ellipse', x: x, y: y, rx: r, ry: r }); };
    G.drawEllipse = function (x, y, w, h) { return this._add({ type: 'ellipse', x: x, y: y, rx: w, ry: h }); };
    G.drawPolygon = function (pts) {
        pts = pts && pts.points ? pts.points : Array.isArray(pts) ? pts : Array.prototype.slice.call(arguments);
        var flat = [];
        for (var i = 0; i < pts.length; i++) { if (pts[i] && pts[i].x !== undefined) flat.push(pts[i].x, pts[i].y); else flat.push(pts[i]); }
        var ops = [];
        for (var k = 0; k + 1 < flat.length; k += 2) ops.push([k ? 'l' : 'm', flat[k], flat[k + 1]]);
        ops.push(['z']);
        return this._add({ type: 'path', ops: ops });
    };
    G.drawStar = function (x, y, points, radius, inner, rotation) {
        inner = inner === undefined ? radius / 2 : inner; rotation = rotation || 0;
        var flat = [], n = points * 2, start = -Math.PI / 2 + rotation;
        for (var i = 0; i < n; i++) { var r = i % 2 ? inner : radius, a = start + i * Math.PI / points; flat.push(x + r * Math.cos(a), y + r * Math.sin(a)); }
        return this.drawPolygon(flat);
    };
    G.drawShape = function (s) {
        switch (s.type) {
            case 4: return this.drawRoundedRect(s.x, s.y, s.width, s.height, s.radius);
            case 2: return this.drawCircle(s.x, s.y, s.radius);
            case 3: return this.drawEllipse(s.x, s.y, s.width, s.height);
            case 0: return this.drawPolygon(s.points);
            default: return this.drawRect(s.x, s.y, s.width, s.height);
        }
    };
    // Path commands accumulate into the current path shape.
    G._op = function (op) {
        if (!this._path) { this._path = { type: 'path', ops: [] }; this.graphicsData.push({ shape: this._path, fill: this._fill, line: lineOf(this) }); }
        this._path.ops.push(op); this._csDirty++; return this;
    };
    G.moveTo = function (x, y) { this._path = null; return this._op(['m', x, y]); };
    G.lineTo = function (x, y) { return this._op(['l', x, y]); };
    G.quadraticCurveTo = function (cx, cy, x, y) { return this._op(['q', cx, cy, x, y]); };
    G.bezierCurveTo = function (a, b, c, d, x, y) { return this._op(['b', a, b, c, d, x, y]); };
    G.arc = function (cx, cy, r, a0, a1, ccw) { return this._op(['a', cx, cy, r, a0, a1, !!ccw]); };
    G.arcTo = function (x1, y1, x2, y2, r) { return this._op(['t', x1, y1, x2, y2, r]); };
    G.closePath = function () { if (this._path) this._op(['z']); return this; };
    G.beginHole = G.endHole = function () { return this; };
    G.clear = function () { this.graphicsData = []; this._fill = null; this._path = null; this._csDirty++; return this; };
    G.isFastRect = function () { return this.graphicsData.length === 1 && this.graphicsData[0].shape.type === 'rect' && !this.graphicsData[0].line; };
    function shapeBounds(s) {
        if (s.type === 'rect' || s.type === 'rrect') return [Math.min(s.x, s.x + s.w), Math.min(s.y, s.y + s.h), Math.max(s.x, s.x + s.w), Math.max(s.y, s.y + s.h)];
        if (s.type === 'ellipse') return [s.x - Math.abs(s.rx), s.y - Math.abs(s.ry), s.x + Math.abs(s.rx), s.y + Math.abs(s.ry)];
        var b = [Infinity, Infinity, -Infinity, -Infinity];
        function pt(x, y) { b[0] = Math.min(b[0], x); b[1] = Math.min(b[1], y); b[2] = Math.max(b[2], x); b[3] = Math.max(b[3], y); }
        s.ops.forEach(function (o) {
            if (o[0] === 'a') { pt(o[1] - o[3], o[2] - o[3]); pt(o[1] + o[3], o[2] + o[3]); }
            else for (var i = 1; i + 1 < o.length; i += 2) if (typeof o[i] === 'number' && typeof o[i + 1] === 'number') pt(o[i], o[i + 1]);
        });
        return b[0] === Infinity ? null : b;
    }
    G.getLocalBounds = function () {
        var r = null;
        this.graphicsData.forEach(function (g) {
            var b = shapeBounds(g.shape);
            if (!b) return;
            var pad = g.line ? g.line.w / 2 : 0, q = new Rectangle(b[0] - pad, b[1] - pad, b[2] - b[0] + pad * 2, b[3] - b[1] + pad * 2);
            if (r) r.enlarge(q); else r = q;
        });
        return r || new Rectangle();
    };
    G.containsPoint = function (p) { var t = this.worldTransform.applyInverse(p); return this.getLocalBounds().contains(t.x, t.y); };
    G._renderWebGL = function (renderer) { if (!this.isMask) renderer.plugins.graphics.render(this); };
    G._renderCanvas = G._renderWebGL;
    G._csOwnBounds = function () { return this.getLocalBounds(); };
    function rgba(color, alpha) { return 'rgba(' + ((color >> 16) & 255) + ',' + ((color >> 8) & 255) + ',' + (color & 255) + ',' + alpha + ')'; }
    // Rasterizes the shapes into this graphics' canvas; returns the canvas
    // origin in local coordinates.
    G._csRaster = function () {
        if (this._csRastered === this._csDirty) return this._csOrigin;
        var b = this.getLocalBounds(), pad = 1;
        var x0 = Math.floor(b.x) - pad, y0 = Math.floor(b.y) - pad, w = Math.ceil(b.x + b.width) + pad - x0, h = Math.ceil(b.y + b.height) + pad - y0;
        if (!this._csCanvas) this._csCanvas = document.createElement('canvas');
        var c = this._csCanvas;
        c.width = Math.max(1, Math.min(8192, w)); c.height = Math.max(1, Math.min(8192, h));
        var ctx = c.getContext('2d');
        ctx.setTransform(1, 0, 0, 1, -x0, -y0);
        for (var i = 0; i < this.graphicsData.length; i++) {
            var d = this.graphicsData[i], s = d.shape;
            ctx.beginPath();
            if (s.type === 'rect') ctx.rect(s.x, s.y, s.w, s.h);
            else if (s.type === 'rrect') ctx.roundRect(s.x, s.y, s.w, s.h, s.r);
            else if (s.type === 'ellipse') ctx.ellipse(s.x, s.y, Math.abs(s.rx), Math.abs(s.ry), 0, 0, Math.PI * 2);
            else s.ops.forEach(function (o) {
                switch (o[0]) {
                    case 'm': ctx.moveTo(o[1], o[2]); break;
                    case 'l': ctx.lineTo(o[1], o[2]); break;
                    case 'q': ctx.quadraticCurveTo(o[1], o[2], o[3], o[4]); break;
                    case 'b': ctx.bezierCurveTo(o[1], o[2], o[3], o[4], o[5], o[6]); break;
                    case 'a': ctx.arc(o[1], o[2], o[3], o[4], o[5], o[6]); break;
                    case 't': ctx.arcTo(o[1], o[2], o[3], o[4], o[5]); break;
                    case 'z': ctx.closePath(); break;
                }
            });
            if (d.fill && d.fill.alpha > 0) { ctx.fillStyle = rgba(d.fill.color, d.fill.alpha); ctx.fill(); }
            if (d.line) { ctx.lineWidth = d.line.w; ctx.strokeStyle = rgba(d.line.color, d.line.alpha); ctx.stroke(); }
        }
        this._csRastered = this._csDirty;
        this._csOrigin = [x0, y0, c.width, c.height];
        return this._csOrigin;
    };
    G.generateCanvasTexture = function () { this._csRaster(); return Texture.fromCanvas(this._csCanvas); };
    PIXI.Graphics = Graphics;

    // Text rendered through a canvas (plugins).
    function TextStyle(s) { var d = { fontFamily: 'Arial', fontSize: 26, fill: 'black', align: 'left', stroke: 'black', strokeThickness: 0, fontWeight: 'normal', fontStyle: 'normal', wordWrap: false, wordWrapWidth: 100, lineHeight: 0, padding: 0, dropShadow: false }; for (var k in d) this[k] = d[k]; if (s) for (var j in s) this[j] = s[j]; }
    TextStyle.prototype.clone = function () { return new TextStyle(this); };
    PIXI.TextStyle = TextStyle;
    function Text(text, style) {
        var canvas = document.createElement('canvas');
        canvas.width = 3; canvas.height = 3;
        Sprite.call(this, Texture.fromCanvas(canvas));
        this.canvas = canvas; this.context = canvas.getContext('2d');
        this._text = ''; this._style = style instanceof TextStyle ? style : new TextStyle(style); this.dirty = true;
        this.text = text === undefined ? '' : text;
    }
    var TX = Text.prototype = Object.create(S);
    TX.constructor = Text;
    TX.updateText = function () {
        if (!this.dirty) return;
        var st = this._style, size = typeof st.fontSize === 'number' ? st.fontSize : parseInt(st.fontSize, 10) || 26;
        var font = (st.fontStyle === 'italic' ? 'italic ' : '') + (st.fontWeight === 'bold' ? 'bold ' : '') + size + 'px ' + (Array.isArray(st.fontFamily) ? st.fontFamily.join(',') : st.fontFamily);
        var lines = String(this._text).split(/\r?\n/);
        this.context.font = font;
        var w = 1;
        for (var i = 0; i < lines.length; i++) w = Math.max(w, this.context.measureText(lines[i]).width);
        var lh = st.lineHeight || size * 1.2, pad = st.strokeThickness + st.padding;
        this.canvas.width = Math.ceil(w + pad * 2); this.canvas.height = Math.ceil(lh * lines.length + pad * 2);
        var ctx = this.context;
        ctx.font = font; ctx.textBaseline = 'alphabetic';
        for (var j = 0; j < lines.length; j++) {
            var y = pad + lh * j + size;
            if (st.strokeThickness) { ctx.strokeStyle = typeof st.stroke === 'number' ? PIXI.utils.hex2string(st.stroke) : st.stroke; ctx.lineWidth = st.strokeThickness; ctx.strokeText(lines[j], pad, y); }
            ctx.fillStyle = typeof st.fill === 'number' ? PIXI.utils.hex2string(st.fill) : Array.isArray(st.fill) ? st.fill[0] : st.fill;
            ctx.fillText(lines[j], pad, y);
        }
        this._texture.baseTexture.update();
        this._texture.frame = new Rectangle(0, 0, this.canvas.width, this.canvas.height);
        this.dirty = false;
    };
    TX._renderWebGL = function (renderer) { this.updateText(); S._renderWebGL.call(this, renderer); };
    TX._renderCanvas = TX._renderWebGL;
    TX.getLocalBounds = function () { this.updateText(); return S.getLocalBounds.call(this); };
    Object.defineProperty(TX, 'text', { get: function () { return this._text; }, set: function (v) { v = String(v === null || v === undefined ? '' : v); if (v !== this._text) { this._text = v; this.dirty = true; } } });
    Object.defineProperty(TX, 'style', { get: function () { return this._style; }, set: function (v) { this._style = v instanceof TextStyle ? v : new TextStyle(v); this.dirty = true; } });
    Object.defineProperty(TX, 'width', { get: function () { this.updateText(); return Math.abs(this.scale.x) * this._texture.orig.width; }, set: function (v) { this.updateText(); this.scale.x = v / this._texture.orig.width; }, configurable: true });
    Object.defineProperty(TX, 'height', { get: function () { this.updateText(); return Math.abs(this.scale.y) * this._texture.orig.height; }, set: function (v) { this.updateText(); this.scale.y = v / this._texture.orig.height; }, configurable: true });
    PIXI.Text = Text;
    PIXI.extras.BitmapText = Text;

    // ---- filters --------------------------------------------------------------------
    // A filter runs as a layer program (GLSL ES fragment shader translated by
    // the native renderer) over its container rendered into a render target
    // of the filter area. Built-in filters follow pixi.js 4.x/5.x (MIT,
    // Mathew Groves, Chad Engler and contributors) in parameters and
    // results; blur and noise are fragment-only formulations.
    var PASS = 'varying vec2 vTextureCoord;uniform sampler2D uSampler;void main(void){gl_FragColor=texture2D(uSampler,vTextureCoord);}';
    function Filter(vertex, fragment, uniforms) {
        this.vertexSrc = vertex || null; this.fragmentSrc = fragment || PASS;
        this.uniforms = {};
        if (uniforms) for (var k in uniforms) { var u = uniforms[k]; this.uniforms[k] = u && typeof u === 'object' && 'value' in u && 'type' in u ? u.value : u; }
        this.enabled = true; this.padding = 0; this.resolution = 1; this.blendMode = 0; this.autoFit = true; this.legacy = false; this.state = {};
    }
    Filter.prototype.apply = function (fm, input, output, clear) { fm.applyFilter(this, input, output, clear); };
    // Passes of this filter: [[fragment source, uniforms], ...].
    Filter.prototype._csPasses = function () { return [[this.fragmentSrc, this.uniforms]]; };
    Object.defineProperty(Filter.prototype, 'program', { get: function () { return { fragmentSrc: this.fragmentSrc, vertexSrc: this.vertexSrc }; } });
    Filter.defaultVertexSrc = 'attribute vec2 aVertexPosition;uniform mat3 projectionMatrix;varying vec2 vTextureCoord;uniform vec4 inputSize;uniform vec4 outputFrame;void main(void){gl_Position=vec4((projectionMatrix*vec3(aVertexPosition*max(outputFrame.zw,vec2(0.))+outputFrame.xy,1.0)).xy,0.0,1.0);vTextureCoord=aVertexPosition*(outputFrame.zw*inputSize.zw);}';
    Filter.defaultFragmentSrc = PASS;
    Filter.SOURCE_KEY_MAP = {};
    PIXI.Filter = Filter;
    function subFilter(F) { F.prototype = Object.create(Filter.prototype); F.prototype.constructor = F; return F; }

    var CM_SRC = 'varying vec2 vTextureCoord;uniform sampler2D uSampler;uniform float m[20];uniform float uAlpha;void main(void){vec4 c=texture2D(uSampler,vTextureCoord);if(uAlpha==0.0){gl_FragColor=c;return;}if(c.a>0.0){c.rgb/=c.a;}vec4 r;' +
        'r.r=m[0]*c.r+m[1]*c.g+m[2]*c.b+m[3]*c.a+m[4];r.g=m[5]*c.r+m[6]*c.g+m[7]*c.b+m[8]*c.a+m[9];r.b=m[10]*c.r+m[11]*c.g+m[12]*c.b+m[13]*c.a+m[14];r.a=m[15]*c.r+m[16]*c.g+m[17]*c.b+m[18]*c.a+m[19];' +
        'vec3 rgb=mix(c.rgb,r.rgb,uAlpha);rgb*=r.a;gl_FragColor=vec4(rgb,r.a);}';
    var ColorMatrixFilter = subFilter(function ColorMatrixFilter() { Filter.call(this, null, CM_SRC); this.uniforms.m = [1, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 1, 0]; this.uniforms.uAlpha = 1; });
    var CM = ColorMatrixFilter.prototype;
    CM._loadMatrix = function (matrix, multiply) {
        var m = matrix;
        if (multiply) { this._multiply(m, this.uniforms.m, matrix); m = this._colorMatrix(m); }
        this.uniforms.m = m;
    };
    CM._multiply = function (out, a, b) {
        var r = new Array(20);
        for (var row = 0; row < 4; row++) for (var col = 0; col < 5; col++) {
            var v = 0; for (var k = 0; k < 4; k++) v += a[row * 5 + k] * b[k * 5 + col];
            r[row * 5 + col] = col === 4 ? v + a[row * 5 + 4] : v;
        }
        for (var i = 0; i < 20; i++) out[i] = r[i];
        return out;
    };
    CM._colorMatrix = function (matrix) { var m = new Float32Array(matrix); m[4] /= 255; m[9] /= 255; m[14] /= 255; m[19] /= 255; return m; };
    CM.brightness = function (b, mul) { this._loadMatrix([b, 0, 0, 0, 0, 0, b, 0, 0, 0, 0, 0, b, 0, 0, 0, 0, 0, 1, 0], mul); };
    CM.greyscale = CM.grayscale = function (s, mul) { this._loadMatrix([s, s, s, 0, 0, s, s, s, 0, 0, s, s, s, 0, 0, 0, 0, 0, 1, 0], mul); };
    CM.blackAndWhite = function (mul) { this._loadMatrix([0.3, 0.6, 0.1, 0, 0, 0.3, 0.6, 0.1, 0, 0, 0.3, 0.6, 0.1, 0, 0, 0, 0, 0, 1, 0], mul); };
    CM.hue = function (rotation, mul) {
        rotation = (rotation || 0) / 180 * Math.PI;
        var c = Math.cos(rotation), s = Math.sin(rotation), w = 1 / 3, q = Math.sqrt(w);
        var a00 = c + (1 - c) * w, a01 = w * (1 - c) - q * s, a02 = w * (1 - c) + q * s;
        var a10 = w * (1 - c) + q * s, a11 = c + w * (1 - c), a12 = w * (1 - c) - q * s;
        var a20 = w * (1 - c) - q * s, a21 = w * (1 - c) + q * s, a22 = c + w * (1 - c);
        this._loadMatrix([a00, a01, a02, 0, 0, a10, a11, a12, 0, 0, a20, a21, a22, 0, 0, 0, 0, 0, 1, 0], mul);
    };
    CM.contrast = function (amount, mul) { var v = (amount || 0) + 1, o = -0.5 * (v - 1); this._loadMatrix([v, 0, 0, 0, o, 0, v, 0, 0, o, 0, 0, v, 0, o, 0, 0, 0, 1, 0], mul); };
    CM.saturate = function (amount, mul) { var x = (amount || 0) * 2 / 3 + 1, y = (x - 1) * -0.5; this._loadMatrix([x, y, y, 0, 0, y, x, y, 0, 0, y, y, x, 0, 0, 0, 0, 0, 1, 0], mul); };
    CM.desaturate = function () { this.saturate(-1); };
    CM.negative = function (mul) { this._loadMatrix([0, 1, 1, 0, 0, 1, 0, 1, 0, 0, 1, 1, 0, 0, 0, 0, 0, 0, 1, 0], mul); };
    CM.sepia = function (mul) { this._loadMatrix([0.393, 0.7689999, 0.18899999, 0, 0, 0.349, 0.6859999, 0.16799999, 0, 0, 0.272, 0.5339999, 0.13099999, 0, 0, 0, 0, 0, 1, 0], mul); };
    CM.technicolor = function (mul) { this._loadMatrix([1.9125277891456083, -0.8545344976951645, -0.09155508482755585, 0, 11.793603434377337, -0.3087833385928097, 1.7658908555458428, -0.10601743074722245, 0, -70.35205161461398, -0.231103377548616, -0.7501899197440212, 1.847597816108189, 0, 30.950940869491138, 0, 0, 0, 1, 0], mul); };
    CM.polaroid = function (mul) { this._loadMatrix([1.438, -0.062, -0.062, 0, 0, -0.122, 1.378, -0.122, 0, 0, -0.016, -0.016, 1.483, 0, 0, 0, 0, 0, 1, 0], mul); };
    CM.toBGR = function (mul) { this._loadMatrix([0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 1, 0], mul); };
    CM.kodachrome = function (mul) { this._loadMatrix([1.1285582396593525, -0.3967382283601348, -0.03992559172921793, 0, 63.72958762196502, -0.16404339962244616, 1.0835251566291304, -0.05498805115633132, 0, 24.732407896706203, -0.16786010706155763, -0.5603416277695248, 1.6014850761964943, 0, 35.62982807460946, 0, 0, 0, 1, 0], mul); };
    CM.browni = function (mul) { this._loadMatrix([0.5997023498159715, 0.34553243048391263, -0.2708298674538042, 0, 47.43192855600873, -0.037703249837783157, 0.8609577587992641, 0.15059552388459913, 0, -36.96841498319127, 0.24113635128153335, -0.07441037908422492, 0.44972182064877153, 0, -7.562075277591283, 0, 0, 0, 1, 0], mul); };
    CM.vintage = function (mul) { this._loadMatrix([0.6279345635605994, 0.3202183420819367, -0.03965408211312453, 0, 9.651285835294123, 0.02578397704808868, 0.6441188644374771, 0.03259127616149294, 0, 7.462829176470591, 0.0466055556782719, -0.0851232987247891, 0.5241648018700465, 0, 5.159190588235296, 0, 0, 0, 1, 0], mul); };
    CM.colorTone = function (desat, toned, light, dark, mul) {
        desat = desat || 0.2; toned = toned || 0.15; light = light || 0xFFE580; dark = dark || 0x338000;
        var lR = (light >> 16 & 255) / 255, lG = (light >> 8 & 255) / 255, lB = (light & 255) / 255, dR = (dark >> 16 & 255) / 255, dG = (dark >> 8 & 255) / 255, dB = (dark & 255) / 255;
        this._loadMatrix([0.3, 0.59, 0.11, 0, 0, lR, lG, lB, desat, 0, dR, dG, dB, toned, 0, lR - dR, lG - dG, lB - dB, 0, 0], mul);
    };
    CM.night = function (i, mul) { i = i || 0.1; this._loadMatrix([i * -2.0, -i, 0, 0, 0, -i, 0, i, 0, 0, 0, i, i * 2.0, 0, 0, 0, 0, 0, 1, 0], mul); };
    CM.predator = function (a, mul) { this._loadMatrix([11.224130630493164 * a, -4.794486999511719 * a, -2.8746118545532227 * a, 0, 0.40342438220977783 * a, -3.6330697536468506 * a, 9.193157196044922 * a, -2.951810836791992 * a, 0, -1.316135048866272 * a, -3.2184197902679443 * a, -4.2375030517578125 * a, 7.476448059082031 * a, 0, 0.8044459223747253 * a, 0, 0, 0, 1, 0], mul); };
    CM.lsd = function (mul) { this._loadMatrix([2, -0.4, 0.5, 0, 0, -0.5, 2, -0.4, 0, 0, -0.4, -0.5, 3, 0, 0, 0, 0, 0, 1, 0], mul); };
    CM.reset = function () { this._loadMatrix([1, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 1, 0], false); };
    Object.defineProperty(CM, 'matrix', { get: function () { return this.uniforms.m; }, set: function (v) { this.uniforms.m = v; } });
    Object.defineProperty(CM, 'alpha', { get: function () { return this.uniforms.uAlpha; }, set: function (v) { this.uniforms.uAlpha = v; } });

    var ALPHA_SRC = 'varying vec2 vTextureCoord;uniform sampler2D uSampler;uniform float uAlpha;void main(void){gl_FragColor=texture2D(uSampler,vTextureCoord)*uAlpha;}';
    var AlphaFilter = subFilter(function AlphaFilter(a) { Filter.call(this, null, ALPHA_SRC); this.uniforms.uAlpha = a === undefined ? 1 : a; });
    Object.defineProperty(AlphaFilter.prototype, 'alpha', { get: function () { return this.uniforms.uAlpha; }, set: function (v) { this.uniforms.uAlpha = v; } });
    var VoidFilter = subFilter(function VoidFilter() { Filter.call(this, null, PASS); });

    // Gaussian blur in one direction: pixi's kernels (5, 7, 9, 11, 13, 15
    // taps by quality) with the per-pass strength split of BlurFilterPass.
    var KERNELS = { 5: [0.153388, 0.221461, 0.250301], 7: [0.071303, 0.131514, 0.189879, 0.214607], 9: [0.028532, 0.067234, 0.124009, 0.179044, 0.20236], 11: [0.0093, 0.028002, 0.065984, 0.121703, 0.175713, 0.198596], 13: [0.002406, 0.009255, 0.027867, 0.065666, 0.121117, 0.174868, 0.197641], 15: [0.000489, 0.002403, 0.009246, 0.02784, 0.065602, 0.120999, 0.174697, 0.197448] };
    function blurSource(size) {
        var k = KERNELS[size], half = Math.ceil(size / 2), lines = '';
        for (var i = 0; i < size; i++) {
            var w = k[i < half ? i : size - 1 - i], off = i - (half - 1);
            lines += 'c+=texture2D(uSampler,clamp(vTextureCoord+dir*' + off.toFixed(1) + ',inputClamp.xy,inputClamp.zw))*' + w + ';';
        }
        return 'varying vec2 vTextureCoord;uniform sampler2D uSampler;uniform vec2 dir;uniform vec4 inputClamp;void main(void){vec4 c=vec4(0.0);' + lines + 'gl_FragColor=c;}';
    }
    function BlurPass(horizontal, strength, quality, kernelSize) {
        Filter.call(this, null, blurSource(kernelSize || 5));
        this.horizontal = horizontal; this.strength = strength === undefined ? 8 : strength; this.passes = quality || 4; this._kernel = kernelSize || 5;
    }
    subFilter(BlurPass);
    Object.defineProperty(BlurPass.prototype, 'blur', { get: function () { return this.strength; }, set: function (v) { this.padding = 1 + Math.abs(v) * 2; this.strength = v; } });
    Object.defineProperty(BlurPass.prototype, 'quality', { get: function () { return this.passes; }, set: function (v) { this.passes = v; } });
    BlurPass.prototype._csPasses = function (area) {
        var out = [], src = this.fragmentSrc;
        var strength = this.strength / this.passes;
        for (var i = 0; i < this.passes; i++) {
            var px = strength / (this.horizontal ? area.width : area.height);
            out.push([src, { dir: this.horizontal ? [px, 0] : [0, px] }]);
            strength = this.strength / this.passes;
        }
        return out;
    };
    var BlurXFilter = subFilter(function BlurXFilter(s, q, r, k) { BlurPass.call(this, true, s, q, k); });
    BlurXFilter.prototype = Object.create(BlurPass.prototype); BlurXFilter.prototype.constructor = BlurXFilter;
    var BlurYFilter = subFilter(function BlurYFilter(s, q, r, k) { BlurPass.call(this, false, s, q, k); });
    BlurYFilter.prototype = Object.create(BlurPass.prototype); BlurYFilter.prototype.constructor = BlurYFilter;
    var BlurFilter = subFilter(function BlurFilter(strength, quality, resolution, kernelSize) {
        Filter.call(this, null, PASS);
        this.blurXFilter = new BlurXFilter(strength, quality, resolution, kernelSize);
        this.blurYFilter = new BlurYFilter(strength, quality, resolution, kernelSize);
        this.blur = strength === undefined ? 8 : strength;
        this.quality = quality || 4;
    });
    Object.defineProperty(BlurFilter.prototype, 'blur', { get: function () { return this.blurXFilter.blur; }, set: function (v) { this.blurXFilter.blur = this.blurYFilter.blur = v; this.padding = Math.max(Math.abs(this.blurXFilter.strength), Math.abs(this.blurYFilter.strength)) * 2; } });
    Object.defineProperty(BlurFilter.prototype, 'blurX', { get: function () { return this.blurXFilter.blur; }, set: function (v) { this.blurXFilter.blur = v; } });
    Object.defineProperty(BlurFilter.prototype, 'blurY', { get: function () { return this.blurYFilter.blur; }, set: function (v) { this.blurYFilter.blur = v; } });
    Object.defineProperty(BlurFilter.prototype, 'quality', { get: function () { return this.blurXFilter.quality; }, set: function (v) { this.blurXFilter.quality = this.blurYFilter.quality = v; } });
    Object.defineProperty(BlurFilter.prototype, 'repeatEdgePixels', { get: function () { return false; }, set: function () {} });
    BlurFilter.prototype._csPasses = function (area) {
        var x = this.blurXFilter.strength ? this.blurXFilter._csPasses(area) : [], y = this.blurYFilter.strength ? this.blurYFilter._csPasses(area) : [];
        var all = x.concat(y);
        return all.length ? all : [[PASS, {}]];
    };

    // pixi's noise: uniform random offset per pixel; the seed varies the
    // pattern (texture-coordinate hash in place of gl_FragCoord).
    var NOISE_SRC = 'varying vec2 vTextureCoord;uniform sampler2D uSampler;uniform float uNoise;uniform float uSeed;uniform vec4 inputSize;' +
        'float rand(vec2 co){return fract(sin(dot(co,vec2(12.9898,78.233)))*43758.5453);}' +
        'void main(){vec4 color=texture2D(uSampler,vTextureCoord);float randomValue=rand(floor(vTextureCoord*inputSize.xy)*uSeed);float diff=(randomValue-0.5)*uNoise;' +
        'if(color.a>0.0){color.rgb/=color.a;}color.r+=diff;color.g+=diff;color.b+=diff;color.rgb*=color.a;gl_FragColor=color;}';
    var NoiseFilter = subFilter(function NoiseFilter(noise, seed) { Filter.call(this, null, NOISE_SRC); this.uniforms.uNoise = noise === undefined ? 0.5 : noise; this.uniforms.uSeed = seed === undefined ? Math.random() : seed; });
    Object.defineProperty(NoiseFilter.prototype, 'noise', { get: function () { return this.uniforms.uNoise; }, set: function (v) { this.uniforms.uNoise = v; } });
    Object.defineProperty(NoiseFilter.prototype, 'seed', { get: function () { return this.uniforms.uSeed; }, set: function (v) { this.uniforms.uSeed = v; } });

    // Filters needing a second texture input are not available yet; they
    // render their container unfiltered and report it once.
    function Unsupported(name) { var F = subFilter(function () { Filter.call(this, null, PASS); this._csUnsupported = name; }); return F; }
    var DisplacementFilter = Unsupported('DisplacementFilter');
    var FXAAFilter = Unsupported('FXAAFilter');
    PIXI.filters = { ColorMatrixFilter: ColorMatrixFilter, AlphaFilter: AlphaFilter, VoidFilter: VoidFilter, BlurFilter: BlurFilter, BlurXFilter: BlurXFilter, BlurYFilter: BlurYFilter, NoiseFilter: NoiseFilter, DisplacementFilter: DisplacementFilter, FXAAFilter: FXAAFilter };
    PIXI.SpriteMaskFilter = Unsupported('SpriteMaskFilter');

    // std140 packing of a program's uniforms (layout from the native translator).
    var layouts = {}, reported = {};
    function layoutOf(src) {
        if (!(src in layouts)) {
            var r = cs('program', src);
            if (typeof r === 'string') { cs('log', 3, 'filter program rejected: ' + r); layouts[src] = null; }
            else layouts[src] = r;
        }
        return layouts[src];
    }
    function flatten(v, out) {
        if (v === null || v === undefined) return out;
        if (typeof v === 'number' || typeof v === 'boolean') { out.push(+v); return out; }
        if (v instanceof Matrix) { out.push(v.a, v.b, 0, v.c, v.d, 0, v.tx, v.ty, 1); return out; }
        if (v.x !== undefined && v.y !== undefined && v.length === undefined) { out.push(v.x, v.y); return out; }
        for (var i = 0; i < v.length; i++) flatten(v[i], out);
        return out;
    }
    function pack(layout, values) {
        var size = layout[0], buf = new ArrayBuffer(size), dv = new DataView(buf);
        var list = layout[2];
        for (var i = 0; i < list.length; i++) {
            var u = list[i], name = u[0], isInt = u[1] === 1, comps = u[2], cols = u[3], count = u[4], off = u[5], stride = u[6];
            var flat = flatten(values[name], []);
            var per = cols ? comps / cols : comps;
            for (var e = 0; e < count; e++) for (var c = 0; c < (cols || 1); c++) for (var k = 0; k < per; k++) {
                var idx = e * comps + c * per + k;
                if (idx >= flat.length) continue;
                var at = off + e * stride + c * 16 + k * 4;
                if (at + 4 > size) continue;
                if (isInt) dv.setInt32(at, flat[idx] | 0, true); else dv.setFloat32(at, flat[idx], true);
            }
        }
        return Array.prototype.slice.call(new Uint32Array(buf));
    }
    // Program records for the frame: [glsl, params...].
    function programFor(src, uniforms, area) {
        var layout = layoutOf(src);
        if (!layout) return null;
        if (layout[1].length > 1) { if (!reported[src]) { reported[src] = 1; cs('log', 2, 'filter with ' + layout[1].length + ' textures is not supported yet'); } return null; }
        var w = area.width, h = area.height, values = {};
        for (var k in uniforms) values[k] = uniforms[k];
        var auto = { inputSize: [w, h, 1 / w, 1 / h], inputPixel: [w, h, 1 / w, 1 / h], inputClamp: [0.5 / w, 0.5 / h, 1 - 0.5 / w, 1 - 0.5 / h], filterClamp: [0.5 / w, 0.5 / h, 1 - 0.5 / w, 1 - 0.5 / h],
            outputFrame: [area.x, area.y, w, h], filterArea: [w, h, area.x, area.y], resolution: 1, dimensions: [w, h] };
        for (var a in auto) if (values[a] === undefined) values[a] = auto[a];
        return [src, pack(layout, values)];
    }

    // ---- renderer -----------------------------------------------------------------
    function Renderer(w, h, options) {
        if (typeof w === 'object') { options = w; w = options.width; h = options.height; }
        options = options || {};
        EventEmitter.call(this);
        this.type = PIXI.RENDERER_TYPE.WEBGL;
        this.width = w || 800; this.height = h || 600;
        this.screen = new Rectangle(0, 0, this.width, this.height);
        this.view = options.view || document.createElement('canvas');
        this.view.width = this.width; this.view.height = this.height;
        this.resolution = options.resolution || 1;
        this.transparent = !!options.transparent; this.autoResize = false; this.blendModes = {}; this.preserveDrawingBuffer = false; this.clearBeforeRender = true; this.roundPixels = false;
        this._backgroundColor = 0;
        var self = this;
        // The view's WebGL context: constants, the recorded viewport and
        // unexecuted calls (MZ's Effekseer drawing sets the viewport).
        this.gl = global.__webglContext(this.view, 'webgl');
        this.state = { setBlendMode: function () {}, push: function () {}, pop: function () {}, resetToDefault: function () {}, setState: function () {} };
        this.filterManager = { pushFilter: function () {}, popFilter: function () {}, applyFilter: function () {}, getRenderTarget: function () { return {}; }, returnRenderTarget: function () {}, calculateScreenSpaceMatrix: function (m) { return m; }, calculateNormalizedScreenSpaceMatrix: function (m) { return m; }, calculateSpriteMatrix: function (m) { return m; } };
        this.textureManager = { updateTexture: function () {}, destroyTexture: function () {} };
        this.textureGC = { run: function () {}, mode: 0 };
        this.extract = {
            canvas: function (rt) { var c = document.createElement('canvas'); var id = rt && rt.baseTexture && rt.baseTexture._csCanvas; if (id) { c.width = rt.baseTexture.width; c.height = rt.baseTexture.height; cs('ctx', 'drawImage', c._csId, 0, id, 0, 0, c.width, c.height, 0, 0, c.width, c.height); } return c; },
            pixels: function (rt) { var c = self.extract.canvas(rt); return c.getContext('2d').getImageData(0, 0, c.width, c.height).data; },
            image: function (rt) { var img = new Image(); return img; },
            base64: function () { return ''; }
        };
        this._recs = []; this._programs = []; this._clipStack = []; this._targets = []; this._ids = new Map(); this._free = []; this._nextId = 0; this._used = new Set(); this._serial = 0;
        var sprite = { render: function (s) { self._sprite(s); }, flush: function () {}, start: function () {}, stop: function () {} };
        this.plugins = {
            sprite: sprite, picture: sprite,
            tilingSprite: { render: function (s) { self._tiling(s); } },
            graphics: { render: function (g) { self._graphics(g); } },
            tilemap: { tileAnim: [0, 0], render: function () {} },
            extract: this.extract,
            interaction: EventEmitter.prototype,
            prepare: { upload: function (o, cb) { if (cb) cb(); }, add: function () {} }
        };
        this.plugins.interaction = new EventEmitter();
    }
    var R = Renderer.prototype = Object.create(EventEmitter.prototype);
    R.constructor = Renderer;
    R.resize = function (w, h) { this.width = w; this.height = h; this.screen.width = w; this.screen.height = h; this.view.width = w; this.view.height = h; };
    R.setObjectRenderer = R.flush = R.reset = R.clear = R.bindRenderTexture = R.bindRenderTarget = R.bindShader = R.bindTexture = R.unbindTexture = R.setTransform = R.bindVao = function () { return this; };
    R.destroy = function () {};
    Object.defineProperty(R, 'backgroundColor', { get: function () { return this._backgroundColor; }, set: function (v) { this._backgroundColor = v; } });
    // A container with active filters renders into a render target covering
    // its filter area; each filter pass then presents the previous target
    // through its program into the next target, the last into the current
    // destination. Returns false when the container renders directly.
    R._filtered = function (obj) {
        var list = obj._filters;
        if (!list || !list.length) return false;
        // Render textures are composed detached, without render targets:
        // their filters are not applied (reported once).
        if (this._detached) { if (!reportedFilter.detached) { reportedFilter.detached = 1; cs('log', 2, 'filters inside render textures are drawn unfiltered'); } return false; }
        var passes = [], pad = 0, blend = 0;
        for (var i = 0; i < list.length; i++) {
            var f = list[i];
            if (!f || f.enabled === false) continue;
            if (f._csUnsupported) {
                if (!reportedFilter[f._csUnsupported]) { reportedFilter[f._csUnsupported] = 1; cs('log', 2, f._csUnsupported + ' is not supported yet; content is drawn unfiltered'); }
                continue;
            }
            passes.push(f); pad = Math.max(pad, f.padding || 0); blend = f.blendMode || 0;
        }
        if (!passes.length) return false;
        // The area in the current destination's coordinates.
        var o = this._origin(), area;
        if (obj.filterArea) {
            var fa = obj.filterArea;
            area = new Rectangle(fa.x - o[0], fa.y - o[1], fa.width, fa.height);
        } else {
            var b = this._worldBounds(obj);
            area = new Rectangle(b.x - pad - o[0], b.y - pad - o[1], b.width + pad * 2, b.height + pad * 2);
        }
        var top = this._targets[this._targets.length - 1];
        var limit = top ? [0, 0, top.w, top.h] : [0, 0, this.width, this.height];
        var x0 = Math.max(Math.floor(area.x), limit[0]), y0 = Math.max(Math.floor(area.y), limit[1]);
        var x1 = Math.min(Math.ceil(area.x + area.width), limit[2]), y1 = Math.min(Math.ceil(area.y + area.height), limit[3]);
        if (x1 <= x0 || y1 <= y0) return true;
        area = new Rectangle(x0, y0, x1 - x0, y1 - y0);
        var absArea = new Rectangle(area.x + o[0], area.y + o[1], area.width, area.height);
        // Programs of every pass, in order.
        var programs = [];
        for (var p = 0; p < passes.length; p++) {
            var ps = passes[p]._csPasses(absArea);
            for (var q = 0; q < ps.length; q++) {
                var prog = programFor(ps[q][0], ps[q][1], absArea);
                if (prog) programs.push(prog);
            }
        }
        if (!programs.length) return false;
        // Contents into the first target, clipped by the target itself.
        var t = this._beginTarget(obj, 0, area);
        var clip = this._clipStack;
        this._clipStack = [];
        obj._renderContents(this);
        this._clipStack = clip;
        this._targets.pop();
        for (var k = 0; k < programs.length; k++) {
            var last = k === programs.length - 1;
            var next = null, m;
            if (last) {
                m = new Matrix(1, 0, 0, 1, area.x, area.y);
            } else {
                next = this._beginTarget(obj, k + 1, area);
                m = new Matrix();
            }
            this._emitOwner(t, m, last ? blend : 0, this._programs.length);
            this._programs.push(programs[k]);
            if (next) this._targets.pop();
            t = next;
        }
        return true;
    };
    var reportedFilter = {};
    // World-space bounds of a display object's subtree.
    R._worldBounds = function (obj) {
        var minX = Infinity, minY = Infinity, maxX = -Infinity, maxY = -Infinity;
        (function walk(o) {
            if (!o.visible || !o.renderable) return;
            var lb = o._csOwnBounds ? o._csOwnBounds() : null;
            if (lb && lb.width > 0 && lb.height > 0) {
                var w = o.worldTransform, xs = [lb.x, lb.x + lb.width], ys = [lb.y, lb.y + lb.height];
                for (var i = 0; i < 2; i++) for (var j = 0; j < 2; j++) {
                    var x = w.a * xs[i] + w.c * ys[j] + w.tx, y = w.b * xs[i] + w.d * ys[j] + w.ty;
                    minX = Math.min(minX, x); maxX = Math.max(maxX, x); minY = Math.min(minY, y); maxY = Math.max(maxY, y);
                }
            }
            if (o.children) for (var k = 0; k < o.children.length; k++) walk(o.children[k]);
        })(obj);
        return minX === Infinity ? new Rectangle(0, 0, 0, 0) : new Rectangle(minX, minY, maxX - minX, maxY - minY);
    };
    // Absolute world position of the current destination's origin.
    R._origin = function () { var t = this._targets[this._targets.length - 1]; return t ? [t.ox, t.oy] : [0, 0]; };
    // Pushes a new target for `area` (in the current destination) and its
    // clearing record; the caller pops it.
    R._beginTarget = function (obj, n, area) {
        var o = this._origin();
        var t = { key: this._key(obj, 'target' + n), w: area.width, h: area.height, ox: o[0] + area.x, oy: o[1] + area.y };
        this._targets.push(t);
        this._recs.push(4, 0, 0, 0, 1, 1, area.width, 0, 0, area.height, 0, 0, 1, 0, 0xffffff, -1, 0, 0, -1, -1, 0, this._key(obj, 'clear' + n), t.key, -1, 0);
        return t;
    };
    // The presenting record of target `t`, drawn into the current destination.
    R._emitOwner = function (t, m, blend, program) {
        var dest = this._targets[this._targets.length - 1];
        this._recs.push(3, 0, 0, 0, t.w, t.h, m.a, m.b, m.c, m.d, m.tx, m.ty, 1, BLEND[blend] || 0, 0xffffff, -1, 0, 0, -1, -1, 0, t.key, dest ? dest.key : -1, program, 0);
    };
    // Stable layer ids per display object and record role, released when
    // unused for a frame.
    R._key = function (obj, role) {
        var uid = obj._csKey || (obj._csKey = ++keySerial);
        var k = uid + ':' + role, id = this._ids.get(k);
        if (id === undefined) { id = this._free.length ? this._free.pop() : ++this._nextId; this._ids.set(k, id); }
        this._used.add(k);
        return id;
    };
    var keySerial = 0;
    // A window layer: windows bottom to top into one target of `area` (in
    // the current destination), each first erasing its rectangle (`rectOf`,
    // world space) so later windows replace earlier ones there; then the
    // target over the destination.
    R._windowLayer = function (layer, windows, area, rectOf, draw) {
        if (!windows.length) return;
        if (this._detached) { for (var d = 0; d < windows.length; d++) draw(windows[d]); return; }
        var t = this._beginTarget(layer, 0, area);
        var clip = this._clipStack;
        this._clipStack = [];
        for (var i = 0; i < windows.length; i++) {
            var r = rectOf(windows[i]);
            if (r[2] > 0 && r[3] > 0) this._emit(2, 0, 0, 0, 1, 1, new Matrix(r[2], 0, 0, r[3], r[0], r[1]), 0, 0, 1, 'dstout', 0xffffff, false, layer, 'erase' + i);
            draw(windows[i]);
        }
        this._clipStack = clip;
        this._targets.pop();
        this._emitOwner(t, new Matrix(1, 0, 0, 1, area.x, area.y), 0, -1);
    };
    R._pushMask = function (obj) {
        var m = obj._mask;
        if (!m) return false;
        if (m.updateTransform && !m.parent) m.updateTransform();
        var b = m.getLocalBounds(), w = m.worldTransform;
        var x0 = w.tx + b.x * w.a, y0 = w.ty + b.y * w.d, x1 = x0 + b.width * w.a, y1 = y0 + b.height * w.d;
        var r = [Math.min(x0, x1), Math.min(y0, y1), Math.abs(x1 - x0), Math.abs(y1 - y0)];
        var top = this._clipStack[this._clipStack.length - 1];
        if (top) { var nx = Math.max(top[0], r[0]), ny = Math.max(top[1], r[1]); r = [nx, ny, Math.max(0, Math.min(top[0] + top[2], r[0] + r[2]) - nx), Math.max(0, Math.min(top[1] + top[3], r[1] + r[3]) - ny)]; }
        this._clipStack.push(r);
        return true;
    };
    R._popMask = function () { this._clipStack.pop(); };
    R.pushClip = function (r) { this._clipStack.push(r); };
    R.popClip = function () { this._clipStack.pop(); };
    // One record: kind (0 canvas, 1 image, 2 white, 3 target presenter,
    // 4 target clear), source id and rectangle, transform, alpha, blend,
    // tint, unused, clip, repeat, layer key, destination key, program.
    R._emit = function (kind, id, sx, sy, sw, sh, m, ox, oy, alpha, blend, tint, repeat, obj, role) {
        var a = m.a, b = m.b, c = m.c, d = m.d;
        var tx = m.tx + a * ox + c * oy, ty = m.ty + b * ox + d * oy;
        var t = this._targets[this._targets.length - 1];
        if (t) { tx -= t.ox; ty -= t.oy; }
        var clip = this._clipStack.length ? this._clipStack[this._clipStack.length - 1] : null;
        var key = this._key(obj || this, role === undefined ? 'r' + (this._serial++) : role);
        this._recs.push(kind, id, sx, sy, sw, sh, a, b, c, d, tx, ty, alpha, BLEND[blend] || 0, tint === undefined ? 0xffffff : tint, -1,
            clip ? clip[0] - (t ? t.ox : 0) : 0, clip ? clip[1] - (t ? t.oy : 0) : 0, clip ? clip[2] : -1, clip ? clip[3] : -1, repeat ? 1 : 0, key, t ? t.key : -1, -1, 0);
    };
    // 5 destination-out (window erasing).
    var BLEND = { 0: 0, 1: 1, 2: 2, 3: 3, 28: 4, dstout: 5 };
    function sourceOf(bt) {
        if (!bt) return null;
        if (bt._csCanvas) return [0, bt._csCanvas];
        var s = __srcOf(bt.source);
        return s;
    }
    R._sprite = function (s) {
        var t = s._texture;
        if (!t || !t.baseTexture) return;
        var src = sourceOf(t.baseTexture);
        if (!src) return;
        var f = t._frame, o = t.orig, tr = t.trim;
        if (!f || f.width <= 0 || f.height <= 0) return;
        var ox = -s._anchor._x * o.width + (tr ? tr.x : 0), oy = -s._anchor._y * o.height + (tr ? tr.y : 0);
        this._emit(src[0], src[1], f.x, f.y, f.width, f.height, s.worldTransform, ox, oy, s.worldAlpha, s.blendMode, s._tint, false, s, 's');
    };
    R._tiling = function (s) {
        var t = s._texture;
        if (!t || !t.baseTexture) return;
        var src = sourceOf(t.baseTexture);
        if (!src) return;
        var f = t._frame;
        if (!f || f.width <= 0 || f.height <= 0) return;
        var W = s._width, H = s._height, sx = s.tileScale.x || 1, sy = s.tileScale.y || 1;
        var tw = f.width * sx, th = f.height * sy;
        if (tw < 1 || th < 1 || W <= 0 || H <= 0) return;
        var px = ((s.tilePosition.x % tw) + tw) % tw, py = ((s.tilePosition.y % th) + th) % th;
        var ax = -s._anchor._x * W, ay = -s._anchor._y * H;
        var w = s.worldTransform;
        // Clip to the sprite's own rectangle.
        var x0 = w.tx + ax * w.a, y0 = w.ty + ay * w.d;
        this._clipStack.push(this._intersect([Math.min(x0, x0 + W * w.a), Math.min(y0, y0 + H * w.d), Math.abs(W * w.a), Math.abs(H * w.d)]));
        var m = new Matrix(w.a * sx, w.b * sx, w.c * sy, w.d * sy, w.tx, w.ty);
        var bt = t.baseTexture;
        if (f.x === 0 && f.y === 0 && f.width >= bt.width && f.height >= bt.height) {
            // Whole-image texture: one layer with repeating texture coordinates.
            var u0 = ((-px / sx) % f.width + f.width) % f.width + f.width, v0 = ((-py / sy) % f.height + f.height) % f.height + f.height;
            this._emit(src[0], src[1], u0 - f.width, v0 - f.height, W / sx, H / sy, m, ax / sx, ay / sy, s.worldAlpha, s.blendMode, s._tint, true, s, 's');
            this._clipStack.pop();
            return;
        }
        var count = 0;
        for (var y = py - th; y < H; y += th) {
            for (var x = px - tw; x < W; x += tw) {
                if (++count > 4096) break;
                this._emit(src[0], src[1], f.x, f.y, f.width, f.height, m, (ax + x) / sx, (ay + y) / sy, s.worldAlpha, s.blendMode, s._tint, false, s, 't' + count);
            }
        }
        this._clipStack.pop();
    };
    R._intersect = function (r) {
        var top = this._clipStack[this._clipStack.length - 1];
        if (!top) return r;
        var nx = Math.max(top[0], r[0]), ny = Math.max(top[1], r[1]);
        return [nx, ny, Math.max(0, Math.min(top[0] + top[2], r[0] + r[2]) - nx), Math.max(0, Math.min(top[1] + top[3], r[1] + r[3]) - ny)];
    };
    R._graphics = function (g) {
        if (!g.graphicsData.length) return;
        var w = g.worldTransform;
        var rects = g.graphicsData.every(function (d) { return d.shape.type === 'rect' && !d.line; });
        if (rects) {
            for (var i = 0; i < g.graphicsData.length; i++) {
                var d = g.graphicsData[i], s = d.shape;
                if (!d.fill || d.fill.alpha <= 0) continue;
                var m = new Matrix(w.a * s.w, w.b * s.w, w.c * s.h, w.d * s.h, w.tx + w.a * s.x + w.c * s.y, w.ty + w.b * s.x + w.d * s.y);
                this._emit(2, 0, 0, 0, 1, 1, m, 0, 0, g.worldAlpha * d.fill.alpha, g.blendMode, multiplyTint(d.fill.color, g.tint), false, g, 'g' + i);
            }
            return;
        }
        var o = g._csRaster();
        this._emit(0, g._csCanvas._csId, 0, 0, o[2], o[3], w, o[0], o[1], g.worldAlpha, g.blendMode, g.tint, false, g, 'raster');
    };
    function multiplyTint(a, b) {
        if (b === undefined || b === 0xffffff) return a;
        return (((a >> 16 & 255) * (b >> 16 & 255) / 255) << 16) | (((a >> 8 & 255) * (b >> 8 & 255) / 255) << 8) | ((a & 255) * (b & 255) / 255);
    }
    R._tile = function (layer, tex, u, v, x, y, w, h, alpha, n) {
        var src = sourceOf(tex.baseTexture);
        if (!src) return;
        this._emit(src[0], src[1], u, v, w, h, layer.worldTransform, x, y, alpha, 0, 0xffffff, false, layer, 'tile' + n);
    };
    R.render = function (stage, renderTexture, clear, transform, skipUpdateTransform) {
        if (!stage) return;
        this._recs = []; this._programs = []; this._clipStack = []; this._targets = []; this._serial = 0; this._used = new Set();
        this._detached = !!renderTexture;
        // Render-texture passes use their own layer ids.
        var ids = this._ids, free = this._free, next = this._nextId;
        if (this._detached) { this._ids = new Map(); this._free = []; this._nextId = 0; }
        if (!skipUpdateTransform) {
            var cacheParent = stage.parent;
            stage.parent = null;
            stage.updateTransform();
            stage.parent = cacheParent;
        }
        stage.renderWebGL(this);
        var self = this;
        if (this._detached) { this._ids = ids; this._free = free; this._nextId = next; this._detached = false; }
        else this._ids.forEach(function (id, k) { if (!self._used.has(k)) { self._ids.delete(k); self._free.push(id); } });
        if (renderTexture) {
            var bt = renderTexture.baseTexture;
            if (bt._csCanvas) cs('free', 0, bt._csCanvas);
            bt._csCanvas = cs('snapshot', this._recs, this._programs, bt.width, bt.height);
            return;
        }
        // MV/MZ movies are a <video> over the canvas, which hideScreen
        // makes transparent while one plays.
        __videoOverlay(this._recs, this.view, function (v) { return self._key(v, 'video'); });
        cs('frame', this._recs, this._programs, this.width, this.height);
        global.__crysirror_frame_presented = true;
    };
    PIXI.WebGLRenderer = PIXI.CanvasRenderer = PIXI.SystemRenderer = Renderer;
    PIXI.autoDetectRenderer = function (w, h, o) { return new Renderer(w, h, o); };
    PIXI.ObjectRenderer = function (r) { this.renderer = r; };
    PIXI.ObjectRenderer.prototype = { start: function () {}, stop: function () {}, flush: function () {}, render: function () {}, destroy: function () {} };
    PIXI.WebGLRenderer.registerPlugin = PIXI.CanvasRenderer.registerPlugin = function () {};
    PIXI.Shader = function () {};
    PIXI.Application = function (o) { o = o || {}; this.renderer = new Renderer(o); this.stage = new Container(); this.view = this.renderer.view; this.ticker = PIXI.ticker.shared; this.screen = this.renderer.screen; };
    PIXI.Application.prototype.render = function () { this.renderer.render(this.stage); };
    PIXI.Application.prototype.destroy = function () {};
    PIXI.loader = { add: function () { return this; }, load: function (cb) { if (cb) cb(this, {}); return this; }, resources: {} };
    PIXI.loaders = { Loader: function () { return PIXI.loader; }, Resource: function () {} };
    PIXI.interaction = { InteractionManager: function () {}, InteractionData: function () {} };
    PIXI.mesh = { Mesh: Container, Rope: Container, Plane: Container, NineSlicePlane: Container };
    PIXI.extras.AnimatedSprite = Sprite;
    PIXI.extras.MovieClip = Sprite;
    PIXI.CanvasTinter = { getTintedTexture: function (s) { return s._texture && s._texture.baseTexture && s._texture.baseTexture.source; }, tintMethod: function () {} };
    PIXI.WebGLRenderer.prototype.renderDisplayObject = R.render;

    // ---- pixi-picture: blend-mode sprites -----------------------------------------
    PIXI.picture = {
        Sprite: function (t) { Sprite.call(this, t); this.pluginName = 'picture'; },
        TilingSprite: function (t, w, h) { TilingSprite.call(this, t, w, h); this.pluginName = 'tilingSprite'; },
        getBlendFilter: function () { return null; },
        PictureRenderer: function () {}, PictureTilingRenderer: function () {}
    };
    PIXI.picture.Sprite.prototype = Object.create(S);
    PIXI.picture.TilingSprite.prototype = Object.create(TS);
    PIXI.extras.PictureSprite = PIXI.picture.Sprite;
    PIXI.extras.PictureTilingSprite = PIXI.picture.TilingSprite;

    // ---- pixi-tilemap -----------------------------------------------------------------
    function RectTileLayer(zIndex, textures) {
        Container.call(this);
        this.z = this.zIndex = zIndex; this.textures = []; this.pointsBuf = []; this.hasAnim = false; this.modificationMarker = 0;
        this.initialize(zIndex, textures);
    }
    var RT = RectTileLayer.prototype = Object.create(C);
    RT.constructor = RectTileLayer;
    RT.initialize = function (z, textures) { this.z = this.zIndex = z; this.setTextures(textures); };
    RT.setTextures = function (t) { if (!t) t = []; else if (!Array.isArray(t)) t = [t]; this.textures = t; };
    RT.clear = function () { this.pointsBuf.length = 0; this.modificationMarker = 0; this.hasAnim = false; this._version = (this._version || 0) + 1; };
    RT.addFrame = function (tex, x, y, animX, animY) { var t = tex; if (typeof tex === 'number') t = this.textures[tex]; else if (typeof tex === 'string') t = Texture.fromImage(tex); this.pointsBuf.push(this.textures.indexOf(t), t.frame.x, t.frame.y, x, y, t.frame.width, t.frame.height, animX || 0, animY || 0); return true; };
    RT.addRect = function (textureId, u, v, x, y, w, h, animX, animY) { this.pointsBuf.push(textureId, u, v, x, y, w, h, animX || 0, animY || 0); if (animX || animY) this.hasAnim = true; this._version = (this._version || 0) + 1; };
    // Tiles are composed into one canvas covering their extent and drawn as a
    // single layer; recomposed when tiles, sources or the animation step change.
    RT._renderWebGL = RT._renderCanvas = function (renderer) {
        var p = this.pointsBuf, anim = renderer.plugins.tilemap.tileAnim;
        if (!p.length) return;
        var key = this._version + ':' + anim[0] + ':' + anim[1];
        if (this._composed !== key) {
            var minX = Infinity, minY = Infinity, maxX = -Infinity, maxY = -Infinity, i;
            for (i = 0; i < p.length; i += 9) { minX = Math.min(minX, p[i + 3]); minY = Math.min(minY, p[i + 4]); maxX = Math.max(maxX, p[i + 3] + p[i + 5]); maxY = Math.max(maxY, p[i + 4] + p[i + 6]); }
            var flat = [], sc = this.parent && this.parent.shadowColor;
            for (i = 0; i < p.length; i += 9) {
                var tid = p[i], x = p[i + 3] - minX, y = p[i + 4] - minY;
                if (tid < 0) { flat.push(2, 0, 0, 0, x, y, p[i + 5], p[i + 6], sc ? sc[3] : 0.5); continue; }
                var tex = this.textures[tid];
                var src = tex && sourceOf(tex.baseTexture);
                if (!src) continue;
                flat.push(src[0], src[1], p[i + 1] + p[i + 7] * anim[0], p[i + 2] + p[i + 8] * anim[1], x, y, p[i + 5], p[i + 6], 1);
            }
            if (!this._canvas) this._canvas = cs('canvas', 1, 1);
            this._w = Math.ceil(maxX - minX); this._h = Math.ceil(maxY - minY); this._ox = minX; this._oy = minY;
            cs('tiles', this._canvas, this._w, this._h, flat);
            this._composed = key;
        }
        renderer._emit(0, this._canvas, 0, 0, this._w, this._h, this.worldTransform, this._ox, this._oy, this.worldAlpha, 0, 0xffffff, false, this, 'tiles');
    };
    RT._csOwnBounds = function () {
        var p = this.pointsBuf;
        if (!p.length) return null;
        var minX = Infinity, minY = Infinity, maxX = -Infinity, maxY = -Infinity;
        for (var i = 0; i < p.length; i += 9) { minX = Math.min(minX, p[i + 3]); minY = Math.min(minY, p[i + 4]); maxX = Math.max(maxX, p[i + 3] + p[i + 5]); maxY = Math.max(maxY, p[i + 4] + p[i + 6]); }
        return new Rectangle(minX, minY, maxX - minX, maxY - minY);
    };
    RT._renderPerTile = function (renderer) {
        var p = this.pointsBuf, anim = renderer.plugins.tilemap.tileAnim;
        for (var i = 0; i < p.length; i += 9) {
            var tid = p[i];
            if (tid < 0) {
                // Shadow rectangle.
                var w = this.worldTransform;
                var m = new Matrix(w.a * p[i + 5], w.b * p[i + 5], w.c * p[i + 6], w.d * p[i + 6], w.tx + w.a * p[i + 3] + w.c * p[i + 4], w.ty + w.b * p[i + 3] + w.d * p[i + 4]);
                var sc = this.parent && this.parent.shadowColor;
                renderer._emit(2, 0, 0, 0, 1, 1, m, 0, 0, this.worldAlpha * (sc ? sc[3] : 0.5), 0, 0x000000, false, this, 'shadow' + i);
                continue;
            }
            var tex = this.textures[tid];
            if (!tex) continue;
            renderer._tile(this, tex, p[i + 1] + p[i + 7] * anim[0], p[i + 2] + p[i + 8] * anim[1], p[i + 3], p[i + 4], p[i + 5], p[i + 6], this.worldAlpha, i);
        }
    };
    function CompositeRectTileLayer(zIndex, bitmaps, useSquare, texPerChild) {
        Container.call(this);
        this.z = this.zIndex = zIndex || 0; this.shadowColor = [0, 0, 0, 0.5]; this.modificationMarker = 0;
        this.initialize(zIndex, bitmaps, useSquare, texPerChild);
    }
    var CRT = CompositeRectTileLayer.prototype = Object.create(C);
    CRT.constructor = CompositeRectTileLayer;
    CRT.initialize = function (z, bitmaps) { this.z = this.zIndex = z || 0; this.texPerChild = 16; if (bitmaps) this.setBitmaps(bitmaps); };
    CRT.setBitmaps = function (bitmaps) {
        this.removeChildren();
        // One child holds every texture: MV's tilemap addresses tilesets by index.
        this.addChild(new RectTileLayer(this.zIndex, bitmaps || []));
    };
    CRT.clear = function () { this.children.forEach(function (c) { c.clear(); }); this.modificationMarker = 0; };
    CRT.addRect = function (num, u, v, x, y, w, h, ax, ay) { if (this.children[0]) this.children[0].addRect(num, u, v, x, y, w, h, ax, ay); };
    CRT.addFrame = function (t, x, y, ax, ay) { if (!this.children.length) this.addChild(new RectTileLayer(this.zIndex, [])); var c = this.children[0]; var i = c.textures.indexOf(t); if (i < 0) { c.textures.push(t); i = c.textures.length - 1; } c.addRect(i, t.frame.x, t.frame.y, x, y, t.frame.width, t.frame.height, ax, ay); return true; };
    CRT.isModified = function () { return false; };
    CRT.clearModify = function () {};
    function ZLayer(tilemap, zIndex) { Container.call(this); this.tilemap = tilemap; this.z = zIndex; }
    var ZL = ZLayer.prototype = Object.create(C);
    ZL.constructor = ZLayer;
    ZL.clear = function () { this.children.forEach(function (c) { if (c.clear) c.clear(); }); this._lastAnimationFrame = -1; };
    ZL.cacheIfDirty = function () {};
    PIXI.tilemap = { RectTileLayer: RectTileLayer, CompositeRectTileLayer: CompositeRectTileLayer, ZLayer: ZLayer, TileRenderer: { SCALE_MODE: 1, DO_CLEAR: true }, GraphicsLayer: Graphics, CanvasTileRenderer: function () {} };
})(this);
