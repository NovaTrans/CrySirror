// SPDX-License-Identifier: MPL-2.0
// CrySirror's PIXI: the display-object API of pixi.js 4 (and the pixi-tilemap
// and pixi-picture plugins) that RPG Maker MV scripts call. The renderer
// walks the tree and submits draw records; composition happens in the
// CrySirror layer presenter, not in this script.
(function (global) {
    'use strict';
    var cs = __cs;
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
        var pushed = renderer._pushFilters(this);
        var masked = renderer._pushMask(this);
        this._renderWebGL(renderer);
        for (var i = 0, n = this.children.length; i < n; i++) this.children[i].renderWebGL(renderer);
        if (masked) renderer._popMask();
        if (pushed) renderer._popFilters();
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

    function Graphics() {
        Container.call(this);
        this.fillAlpha = 1; this.lineWidth = 0; this.lineColor = 0; this.tint = 0xffffff; this.blendMode = 0;
        this._fill = null; this.graphicsData = []; this.boundsPadding = 0; this.isMask = false;
    }
    var G = Graphics.prototype = Object.create(C);
    G.constructor = Graphics;
    G.beginFill = function (color, alpha) { this._fill = { color: color || 0, alpha: alpha === undefined ? 1 : alpha }; return this; };
    G.endFill = function () { this._fill = null; return this; };
    G.lineStyle = function (w, color, alpha) { this.lineWidth = w || 0; this.lineColor = color || 0; this.lineAlpha = alpha === undefined ? 1 : alpha; return this; };
    G.drawRect = function (x, y, w, h) { this.graphicsData.push({ shape: new Rectangle(x, y, w, h), fill: this._fill, line: this.lineWidth > 0 ? { w: this.lineWidth, color: this.lineColor, alpha: this.lineAlpha } : null }); return this; };
    G.drawRoundedRect = function (x, y, w, h) { return this.drawRect(x, y, w, h); };
    G.drawCircle = function (x, y, r) { this.graphicsData.push({ shape: new PIXI.Circle(x, y, r), fill: this._fill }); return this; };
    G.drawEllipse = function (x, y, w, h) { this.graphicsData.push({ shape: new PIXI.Circle(x, y, Math.max(w, h)), fill: this._fill }); return this; };
    G.drawPolygon = function (pts) { pts = pts.points || pts; var xs = [], ys = []; for (var i = 0; i < pts.length; i += 2) { xs.push(pts[i].x !== undefined ? pts[i].x : pts[i]); ys.push(pts[i].y !== undefined ? pts[i].y : pts[i + 1]); } var x0 = Math.min.apply(null, xs), y0 = Math.min.apply(null, ys); return this.drawRect(x0, y0, Math.max.apply(null, xs) - x0, Math.max.apply(null, ys) - y0); };
    G.drawShape = function (s) { return s.radius !== undefined && s.width === undefined ? this.drawCircle(s.x, s.y, s.radius) : this.drawRect(s.x, s.y, s.width, s.height); };
    G.moveTo = G.lineTo = G.quadraticCurveTo = G.bezierCurveTo = G.arc = G.arcTo = function () { return this; };
    G.clear = function () { this.graphicsData = []; this._fill = null; return this; };
    G.getLocalBounds = function () { var r = null; this.graphicsData.forEach(function (g) { var s = g.shape; var b = s.radius !== undefined && s.width === undefined ? new Rectangle(s.x - s.radius, s.y - s.radius, s.radius * 2, s.radius * 2) : new Rectangle(s.x, s.y, s.width, s.height); if (r) r.enlarge(b); else r = b; }); return r || new Rectangle(); };
    G.containsPoint = function (p) { var t = this.worldTransform.applyInverse(p); return this.getLocalBounds().contains(t.x, t.y); };
    G._renderWebGL = function (renderer) { if (!this.isMask) renderer.plugins.graphics.render(this); };
    G._renderCanvas = G._renderWebGL;
    G.generateCanvasTexture = function () { return Texture.WHITE; };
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
    function Filter(vertex, fragment, uniforms) { this.vertexSrc = vertex; this.fragmentSrc = fragment; this.uniforms = uniforms || {}; this.enabled = true; this.padding = 0; this.resolution = 1; this.blendMode = 0; this.autoFit = true; }
    Filter.prototype.apply = function (fm, input, output, clear) { fm.applyFilter(this, input, output, clear); };
    Filter.defaultVertexSrc = ''; Filter.defaultFragmentSrc = '';
    PIXI.Filter = Filter;
    function ColorMatrixFilter() { Filter.call(this); this.uniforms.m = [1, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 1, 0]; this.alpha = 1; }
    var CM = ColorMatrixFilter.prototype = Object.create(Filter.prototype);
    CM.constructor = ColorMatrixFilter;
    CM._loadMatrix = function (m, multiply) {
        if (multiply) {
            var a = this.uniforms.m, r = new Array(20);
            for (var row = 0; row < 4; row++) for (var col = 0; col < 5; col++) {
                var v = 0; for (var k = 0; k < 4; k++) v += a[row * 5 + k] * m[k * 5 + col];
                if (col === 4) v += a[row * 5 + 4];
                r[row * 5 + col] = v;
            }
            m = r;
        }
        this.uniforms.m = m;
    };
    CM.reset = function () { this._loadMatrix([1, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 1, 0], false); };
    CM.brightness = function (b, mult) { this._loadMatrix([b, 0, 0, 0, 0, 0, b, 0, 0, 0, 0, 0, b, 0, 0, 0, 0, 0, 1, 0], mult); };
    CM.greyscale = CM.grayscale = function (s, mult) { this._loadMatrix([s, s, s, 0, 0, s, s, s, 0, 0, s, s, s, 0, 0, 0, 0, 0, 1, 0], mult); };
    CM.desaturate = function () { this.saturate(-1); };
    CM.saturate = function (amount, mult) { var x = (amount || 0) * 2 / 3 + 1, y = (x - 1) * -0.5; this._loadMatrix([x, y, y, 0, 0, y, x, y, 0, 0, y, y, x, 0, 0, 0, 0, 0, 1, 0], mult); };
    CM.tint = function (c, mult) { var r = (c >> 16) & 255, g = (c >> 8) & 255, b = c & 255; this._loadMatrix([r / 255, 0, 0, 0, 0, 0, g / 255, 0, 0, 0, 0, 0, b / 255, 0, 0, 0, 0, 0, 1, 0], mult); };
    CM.hue = function () {};
    CM.contrast = function () {};
    CM.negative = function (mult) { this._loadMatrix([-1, 0, 0, 1, 0, 0, -1, 0, 1, 0, 0, 0, -1, 1, 0, 0, 0, 0, 1, 0], mult); };
    CM.night = CM.predator = CM.lsd = CM.sepia = CM.technicolor = CM.polaroid = CM.toBGR = CM.kodachrome = CM.browni = CM.vintage = CM.colorTone = function () {};
    Object.defineProperty(CM, 'matrix', { get: function () { return this.uniforms.m; }, set: function (v) { this.uniforms.m = v; } });
    PIXI.filters = {
        ColorMatrixFilter: ColorMatrixFilter,
        VoidFilter: function () { Filter.call(this); },
        AlphaFilter: function (a) { Filter.call(this); this.alpha = a === undefined ? 1 : a; },
        BlurFilter: function (s) { Filter.call(this); this.blur = s || 8; this.blurX = this.blurY = this.blur; this.quality = 1; },
        BlurXFilter: function () { Filter.call(this); }, BlurYFilter: function () { Filter.call(this); },
        DisplacementFilter: function () { Filter.call(this); this.scale = new Point(); },
        NoiseFilter: function () { Filter.call(this); }, FXAAFilter: function () { Filter.call(this); }
    };
    ['VoidFilter', 'AlphaFilter', 'BlurFilter', 'BlurXFilter', 'BlurYFilter', 'DisplacementFilter', 'NoiseFilter', 'FXAAFilter'].forEach(function (n) { PIXI.filters[n].prototype = Object.create(Filter.prototype); PIXI.filters[n].prototype.constructor = PIXI.filters[n]; });
    PIXI.SpriteMaskFilter = function () { Filter.call(this); };

    // Colour matrix -> multiply/add/mono approximation for the layer filter.
    function filterRecord(m, alpha) {
        // Saturation from the off-diagonal mixing, scale and offset per channel.
        var mono = 0;
        var off = Math.abs(m[1]) + Math.abs(m[2]) + Math.abs(m[5]) + Math.abs(m[7]) + Math.abs(m[10]) + Math.abs(m[11]);
        if (off > 0.001) { var x = m[0], y = m[1]; var sat = x - y; mono = Math.max(0, Math.min(1, 1 - sat)); }
        var mr = m[0] + m[1] + m[2], mg = m[5] + m[6] + m[7], mb = m[10] + m[11] + m[12];
        return [mr, mg, mb, m[4] / (m[4] > 1 || m[4] < -1 ? 255 : 1), m[9] / (m[9] > 1 || m[9] < -1 ? 255 : 1), m[14] / (m[14] > 1 || m[14] < -1 ? 255 : 1), mono, alpha];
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
        var fakeGL = new Proxy({}, { get: function (t, k) { if (k in t) return t[k]; return typeof k === 'string' && /^[A-Z_0-9]+$/.test(k) ? 0 : function () { return null; }; } });
        this.gl = fakeGL;
        this.state = { setBlendMode: function () {}, push: function () {}, pop: function () {}, resetToDefault: function () {}, setState: function () {} };
        this.filterManager = { pushFilter: function () {}, popFilter: function () {}, applyFilter: function () {}, getRenderTarget: function () { return {}; }, returnRenderTarget: function () {}, calculateScreenSpaceMatrix: function (m) { return m; }, calculateNormalizedScreenSpaceMatrix: function (m) { return m; }, calculateSpriteMatrix: function (m) { return m; } };
        this.textureManager = { updateTexture: function () {}, destroyTexture: function () {} };
        this.textureGC = { run: function () {}, mode: 0 };
        this.extract = {
            canvas: function (rt) { var c = document.createElement('canvas'); var id = rt && rt.baseTexture && rt.baseTexture._csCanvas; if (id) { c.width = rt.baseTexture.width; c.height = rt.baseTexture.height; cs('draw', c._csId, 0, id, 0, 0, c.width, c.height, 0, 0, c.width, c.height, 1, 'copy', false); } return c; },
            pixels: function (rt) { var c = self.extract.canvas(rt); return c.getContext('2d').getImageData(0, 0, c.width, c.height).data; },
            image: function (rt) { var img = new Image(); return img; },
            base64: function () { return ''; }
        };
        this._recs = []; this._filters = []; this._filterStack = []; this._clipStack = [];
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
    R._pushFilters = function (obj) {
        var f = obj._filters;
        if (!f || !f.length) return false;
        var rec = null;
        for (var i = 0; i < f.length; i++) {
            var x = f[i];
            if (!x || x.enabled === false) continue;
            if (x.uniforms && x.uniforms.m && x.uniforms.m.length === 20) rec = filterRecord(x.uniforms.m, 1);
            else if (x.alpha !== undefined && !(x instanceof ColorMatrixFilter)) rec = rec || [1, 1, 1, 0, 0, 0, 0, x.alpha];
        }
        if (!rec) return false;
        this._filters.push(rec);
        this._filterStack.push(this._filters.length - 1);
        return true;
    };
    R._popFilters = function () { this._filterStack.pop(); };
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
    R._emit = function (kind, id, sx, sy, sw, sh, m, ox, oy, alpha, blend, tint, repeat) {
        var a = m.a, b = m.b, c = m.c, d = m.d;
        var tx = m.tx + a * ox + c * oy, ty = m.ty + b * ox + d * oy;
        var f = this._filterStack.length ? this._filterStack[this._filterStack.length - 1] : -1;
        var clip = this._clipStack.length ? this._clipStack[this._clipStack.length - 1] : null;
        this._recs.push(kind, id, sx, sy, sw, sh, a, b, c, d, tx, ty, alpha, BLEND[blend] || 0, tint === undefined ? 0xffffff : tint, f,
            clip ? clip[0] : 0, clip ? clip[1] : 0, clip ? clip[2] : -1, clip ? clip[3] : -1, repeat ? 1 : 0);
    };
    var BLEND = { 0: 0, 1: 1, 2: 2, 3: 3, 28: 4 };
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
        this._emit(src[0], src[1], f.x, f.y, f.width, f.height, s.worldTransform, ox, oy, s.worldAlpha, s.blendMode, s._tint);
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
            this._emit(src[0], src[1], u0 - f.width, v0 - f.height, W / sx, H / sy, m, ax / sx, ay / sy, s.worldAlpha, s.blendMode, s._tint, true);
            this._clipStack.pop();
            return;
        }
        var count = 0;
        for (var y = py - th; y < H; y += th) {
            for (var x = px - tw; x < W; x += tw) {
                if (++count > 4096) break;
                this._emit(src[0], src[1], f.x, f.y, f.width, f.height, m, (ax + x) / sx, (ay + y) / sy, s.worldAlpha, s.blendMode, s._tint);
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
        for (var i = 0; i < g.graphicsData.length; i++) {
            var d = g.graphicsData[i], s = d.shape;
            if (d.fill && s.width !== undefined) {
                var w = g.worldTransform;
                var m = new Matrix(w.a * s.width, w.b * s.width, w.c * s.height, w.d * s.height, w.tx + w.a * s.x + w.c * s.y, w.ty + w.b * s.x + w.d * s.y);
                this._emit(2, 0, 0, 0, 1, 1, m, 0, 0, g.worldAlpha * d.fill.alpha, g.blendMode, d.fill.color);
            }
        }
    };
    R._tile = function (layer, tex, u, v, x, y, w, h, alpha) {
        var src = sourceOf(tex.baseTexture);
        if (!src) return;
        this._emit(src[0], src[1], u, v, w, h, layer.worldTransform, x, y, alpha, 0, 0xffffff);
    };
    R.render = function (stage, renderTexture, clear, transform, skipUpdateTransform) {
        if (!stage) return;
        this._recs = []; this._filters = []; this._filterStack = []; this._clipStack = [];
        if (!skipUpdateTransform) {
            var cacheParent = stage.parent;
            stage.parent = null;
            stage.updateTransform();
            stage.parent = cacheParent;
        }
        stage.renderWebGL(this);
        var flat = [];
        for (var i = 0; i < this._filters.length; i++) flat.push.apply(flat, this._filters[i]);
        if (renderTexture) {
            var bt = renderTexture.baseTexture;
            if (bt._csCanvas) cs('free', 0, bt._csCanvas);
            bt._csCanvas = cs('snapshot', this._recs, flat, bt.width, bt.height);
            return;
        }
        cs('frame', this._recs, flat, this.width, this.height);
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
        renderer._emit(0, this._canvas, 0, 0, this._w, this._h, this.worldTransform, this._ox, this._oy, this.worldAlpha, 0, 0xffffff);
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
                renderer._emit(2, 0, 0, 0, 1, 1, m, 0, 0, this.worldAlpha * (sc ? sc[3] : 0.5), 0, 0x000000);
                continue;
            }
            var tex = this.textures[tid];
            if (!tex) continue;
            renderer._tile(this, tex, p[i + 1] + p[i + 7] * anim[0], p[i + 2] + p[i + 8] * anim[1], p[i + 3], p[i + 4], p[i + 5], p[i + 6], this.worldAlpha);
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
