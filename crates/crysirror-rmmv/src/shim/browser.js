// SPDX-License-Identifier: MPL-2.0
// CrySirror browser layer for RPG Maker MV/MZ: the window, document, canvas,
// image, request, storage, timer and input APIs the core scripts and common
// plugins use. Pixels, files, text and audio go through the native __cs.
(function (global) {
    'use strict';
    var cs = __cs;
    global.window = global;
    global.self = global;
    global.top = global;
    global.parent = global;
    global.globalThis = global;

    // ---- events -------------------------------------------------------------
    function EventTargetMixin(obj) {
        obj._listeners = {};
        obj.addEventListener = function (type, fn, opts) {
            if (!fn) return;
            (this._listeners[type] = this._listeners[type] || []).push(fn);
        };
        obj.removeEventListener = function (type, fn) {
            var l = this._listeners[type];
            if (l) { var i = l.indexOf(fn); if (i >= 0) l.splice(i, 1); }
        };
        obj.dispatchEvent = function (ev) {
            ev.target = ev.target || this;
            ev.currentTarget = this;
            var l = (this._listeners[ev.type] || []).slice();
            for (var i = 0; i < l.length; i++) {
                try {
                    if (typeof l[i] === 'function') l[i].call(this, ev); else if (l[i] && l[i].handleEvent) l[i].handleEvent(ev);
                } catch (e) { __report(e, 'listener ' + ev.type); }
            }
            var h = this['on' + ev.type];
            if (typeof h === 'function') { try { h.call(this, ev); } catch (e) { __report(e, 'on' + ev.type); } }
            return !ev.defaultPrevented;
        };
        return obj;
    }
    function Event(type, init) {
        this.type = type;
        this.defaultPrevented = false;
        if (init) for (var k in init) this[k] = init[k];
    }
    Event.prototype.preventDefault = function () { this.defaultPrevented = true; };
    Event.prototype.stopPropagation = function () {};
    Event.prototype.stopImmediatePropagation = function () {};
    global.Event = Event;
    global.CustomEvent = function (type, init) { Event.call(this, type, init); this.detail = init && init.detail; };
    global.CustomEvent.prototype = Object.create(Event.prototype);
    global.__report = function (e, where) {
        cs('log', 3, (where ? where + ': ' : '') + (e && e.stack ? e.message + '\n' + e.stack : String(e)));
    };
    EventTargetMixin(global);
    global.EventTarget = function () { EventTargetMixin(this); };

    // ---- console --------------------------------------------------------------
    function fmt(args) { return Array.prototype.map.call(args, function (a) { try { return typeof a === 'object' ? JSON.stringify(a) : String(a); } catch (e) { return String(a); } }).join(' '); }
    global.console = {
        log: function () { cs('log', 1, fmt(arguments)); }, info: function () { cs('log', 1, fmt(arguments)); },
        debug: function () {}, trace: function () {}, warn: function () { cs('log', 2, fmt(arguments)); },
        error: function () { cs('log', 3, fmt(arguments)); }, assert: function () {}, time: function () {}, timeEnd: function () {}, group: function () {}, groupEnd: function () {}, table: function () {}
    };
    global.alert = function (m) { cs('log', 2, 'alert: ' + m); };
    global.confirm = function (m) { cs('log', 2, 'confirm: ' + m); return true; };
    global.prompt = function () { return null; };

    // ---- time and timers -----------------------------------------------------
    var frameTime = 0;
    global.performance = { now: function () { return frameTime; }, mark: function () {}, measure: function () {} };
    var timers = [], nextTimer = 1, rafQueue = [], nextRaf = 1;
    global.setTimeout = function (fn, ms) {
        var args = Array.prototype.slice.call(arguments, 2);
        var id = nextTimer++;
        timers.push({ id: id, at: frameTime + (+ms || 0), fn: fn, args: args, every: 0 });
        return id;
    };
    global.setInterval = function (fn, ms) {
        var id = global.setTimeout.apply(null, arguments);
        timers[timers.length - 1].every = Math.max(1, +ms || 0);
        return id;
    };
    global.clearTimeout = global.clearInterval = function (id) {
        for (var i = 0; i < timers.length; i++) if (timers[i].id === id) { timers.splice(i, 1); return; }
    };
    global.setImmediate = function (fn) { return global.setTimeout(fn, 0); };
    global.queueMicrotask = function (fn) { Promise.resolve().then(fn); };
    global.requestAnimationFrame = function (cb) { var id = nextRaf++; rafQueue.push({ id: id, cb: cb }); return id; };
    global.cancelAnimationFrame = function (id) { rafQueue = rafQueue.filter(function (r) { return r.id !== id; }); };
    global.webkitRequestAnimationFrame = global.requestAnimationFrame;

    // ---- DOM ------------------------------------------------------------------
    var registry = {};
    function Style() {}
    function Element(tag) {
        EventTargetMixin(this);
        this.tagName = tag.toUpperCase();
        this.nodeName = this.tagName;
        this.style = new Style();
        this.children = [];
        this.childNodes = this.children;
        this.parentNode = null;
        this.attributes = {};
        this.classList = { _c: [], add: function (c) { this._c.push(c); }, remove: function (c) { this._c = this._c.filter(function (x) { return x !== c; }); }, contains: function (c) { return this._c.indexOf(c) >= 0; }, toggle: function () {} };
        this._id = '';
        this.textContent = '';
        this.offsetLeft = 0; this.offsetTop = 0;
    }
    Object.defineProperty(Element.prototype, 'id', { get: function () { return this._id; }, set: function (v) { if (this._id) delete registry[this._id]; this._id = v; if (v) registry[v] = this; } });
    Object.defineProperty(Element.prototype, 'innerHTML', { get: function () { return this._html || ''; }, set: function (v) { this._html = v; if (v === '') this.children.length = 0; } });
    Object.defineProperty(Element.prototype, 'firstChild', { get: function () { return this.children[0] || null; } });
    Object.defineProperty(Element.prototype, 'offsetWidth', { get: function () { return this.width || 0; } });
    Object.defineProperty(Element.prototype, 'offsetHeight', { get: function () { return this.height || 0; } });
    Object.defineProperty(Element.prototype, 'clientWidth', { get: function () { return this.width || global.innerWidth; } });
    Object.defineProperty(Element.prototype, 'clientHeight', { get: function () { return this.height || global.innerHeight; } });
    Element.prototype.appendChild = function (c) {
        if (c.parentNode) c.parentNode.removeChild(c);
        this.children.push(c);
        c.parentNode = this;
        if (c.tagName === 'SCRIPT') __runScript(c);
        return c;
    };
    Element.prototype.insertBefore = function (c, ref) {
        if (c.parentNode) c.parentNode.removeChild(c);
        var i = this.children.indexOf(ref);
        if (i < 0) this.children.push(c); else this.children.splice(i, 0, c);
        c.parentNode = this;
        if (c.tagName === 'SCRIPT') __runScript(c);
        return c;
    };
    Element.prototype.removeChild = function (c) {
        var i = this.children.indexOf(c);
        if (i >= 0) this.children.splice(i, 1);
        c.parentNode = null;
        return c;
    };
    Element.prototype.remove = function () { if (this.parentNode) this.parentNode.removeChild(this); };
    Element.prototype.setAttribute = function (k, v) { this.attributes[k] = String(v); if (k === 'id') this.id = v; };
    Element.prototype.getAttribute = function (k) { return this.attributes.hasOwnProperty(k) ? this.attributes[k] : null; };
    Element.prototype.removeAttribute = function (k) { delete this.attributes[k]; };
    Element.prototype.getBoundingClientRect = function () { return { left: 0, top: 0, x: 0, y: 0, width: this.width || global.innerWidth, height: this.height || global.innerHeight, right: this.width || global.innerWidth, bottom: this.height || global.innerHeight }; };
    Element.prototype.focus = function () {};
    Element.prototype.blur = function () {};
    Element.prototype.click = function () {};
    Element.prototype.querySelector = function () { return null; };
    Element.prototype.querySelectorAll = function () { return []; };
    Element.prototype.getElementsByTagName = function (t) { t = t.toUpperCase(); return this.children.filter(function (c) { return c.tagName === t; }); };
    Element.prototype.requestFullscreen = function () { return Promise.resolve(); };
    global.Element = global.HTMLElement = Element;

    global.__runScript = function (el) {
        var url = el.src || el.attributes.src;
        if (!url) { if (el.text || el.textContent) { try { (0, eval)(el.text || el.textContent); } catch (e) { __report(e, 'inline script'); } } return; }
        var code = cs('read', url, 'text');
        if (code === null) {
            cs('log', 2, 'script not found: ' + url);
            global.setTimeout(function () { el.dispatchEvent(new Event('error')); }, 0);
            return;
        }
        if (__replaced(url)) { global.setTimeout(function () { el.dispatchEvent(new Event('load')); }, 0); return; }
        try { (0, eval)(code + '\n//# sourceURL=' + url); } catch (e) { __report(e, url); }
        global.setTimeout(function () { el.dispatchEvent(new Event('load')); }, 0);
    };
    global.__replaced = function (url) {
        var n = String(url).split('/').pop().toLowerCase();
        return ['pixi.js', 'pixi.min.js', 'pixi-tilemap.js', 'pixi-picture.js', 'fpsmeter.js', 'iphone-inline-video.browser.js', 'effekseer.min.js', 'vorbisdecoder.js', 'pixi-filters.js'].indexOf(n) >= 0;
    };

    // Stand-ins for the replaced libraries (fpsmeter, iphone-inline-video).
    global.FPSMeter = function () {};
    global.FPSMeter.prototype = { tickStart: function () {}, tick: function () {}, show: function () {}, hide: function () {}, destroy: function () {}, pause: function () {}, resume: function () {} };
    global.makeVideoPlayableInline = function () {};
    // Page scripts: present in the document, already executed by the host.
    global.__registerScript = function (src) {
        var el = new Element('script');
        el.src = src;
        el.attributes.src = src;
        body.children.push(el);
        el.parentNode = body;
    };
    var body = new Element('body'), head = new Element('head'), html = new Element('html');
    html.appendChild(head); html.appendChild(body);
    var document = EventTargetMixin({
        body: body, head: head, documentElement: html, readyState: 'complete', hidden: false, visibilityState: 'visible', title: '',
        cookie: '', characterSet: 'UTF-8', fullscreenElement: null, fullscreenEnabled: true,
        createElement: function (tag) {
            tag = String(tag).toLowerCase();
            if (tag === 'canvas') return new HTMLCanvasElement();
            if (tag === 'img') return new Image();
            if (tag === 'audio') return new Audio();
            if (tag === 'video') return new HTMLVideoElement();
            return new Element(tag);
        },
        createElementNS: function (ns, tag) { return document.createElement(tag); },
        createTextNode: function (t) { var e = new Element('#text'); e.textContent = t; return e; },
        createDocumentFragment: function () { return new Element('#fragment'); },
        getElementById: function (id) { return registry[id] || null; },
        getElementsByTagName: function (t) { t = t.toUpperCase(); if (t === 'BODY') return [body]; if (t === 'HEAD') return [head]; return body.getElementsByTagName(t); },
        querySelector: function (sel) { if (sel && sel[0] === '#') return registry[sel.slice(1)] || null; if (sel === 'body') return body; return null; },
        querySelectorAll: function () { return []; },
        exitFullscreen: function () { return Promise.resolve(); },
        hasFocus: function () { return true; },
        fonts: { ready: Promise.resolve(), load: function () { return Promise.resolve([]); }, check: function () { return true; }, add: function () {}, forEach: function () {} },
    });
    // `fonts.ready` resolves to the FontFaceSet itself (MV keeps it for check()).
    document.fonts.ready = Promise.resolve(document.fonts);
    global.document = document;
    global.HTMLDocument = function () {};

    // ---- canvas ---------------------------------------------------------------
    function HTMLCanvasElement() {
        Element.call(this, 'canvas');
        this._w = 300; this._h = 150;
        this._csId = cs('canvas', 300, 150);
        this._ctx = null;
    }
    HTMLCanvasElement.prototype = Object.create(Element.prototype);
    Object.defineProperty(HTMLCanvasElement.prototype, 'width', { get: function () { return this._w; }, set: function (v) { v = Math.max(0, Math.floor(+v || 0)); this._w = v; cs('resize', this._csId, v, this._h); if (this._ctx) this._ctx._reset(); } });
    Object.defineProperty(HTMLCanvasElement.prototype, 'height', { get: function () { return this._h; }, set: function (v) { v = Math.max(0, Math.floor(+v || 0)); this._h = v; cs('resize', this._csId, this._w, v); if (this._ctx) this._ctx._reset(); } });
    HTMLCanvasElement.prototype.getContext = function (type) {
        if (type === '2d') { if (!this._ctx) this._ctx = new CanvasRenderingContext2D(this); return this._ctx; }
        return null;
    };
    HTMLCanvasElement.prototype.toDataURL = function () { return 'data:image/png;base64,'; };
    HTMLCanvasElement.prototype.toBlob = function (cb) { cb(new Blob([])); };
    HTMLCanvasElement.prototype.captureStream = function () { return {}; };
    global.HTMLCanvasElement = HTMLCanvasElement;

    function srcOf(img) {
        if (!img) return null;
        if (img._csId !== undefined && img instanceof HTMLCanvasElement) return [0, img._csId, img._w, img._h];
        if (img._csImage) return [1, img._csImage, img.width, img.height];
        if (img.canvas && img.canvas._csId !== undefined) return [0, img.canvas._csId, img.canvas._w, img.canvas._h];
        if (img._csCanvas) return [0, img._csCanvas, img.width, img.height];
        return null;
    }
    global.__srcOf = srcOf;

    function parseFont(f) {
        var m = /(italic\s+)?(bold\s+|\d00\s+)?(italic\s+)?([\d.]+)px\s+(.+)$/i.exec(String(f));
        if (!m) return { size: 10, family: 'sans-serif', bold: false, italic: false };
        return { size: parseFloat(m[4]), family: m[5], bold: !!m[2] && !/^[1-5]00/.test(m[2]), italic: !!(m[1] || m[3]) };
    }
    function CanvasGradient(x0, y0, x1, y1) { this.x0 = x0; this.y0 = y0; this.x1 = x1; this.y1 = y1; this.stops = []; }
    CanvasGradient.prototype.addColorStop = function (t, c) { this.stops.push(t, String(c)); };
    function CanvasPattern(img) { this.img = img; }
    function CanvasRenderingContext2D(canvas) {
        this.canvas = canvas;
        this._reset();
    }
    var CRC = CanvasRenderingContext2D.prototype;
    CRC._reset = function () {
        this.fillStyle = '#000000'; this.strokeStyle = '#000000'; this.globalAlpha = 1; this.globalCompositeOperation = 'source-over';
        this.font = '10px sans-serif'; this.textAlign = 'start'; this.textBaseline = 'alphabetic'; this.lineWidth = 1; this.lineJoin = 'miter'; this.lineCap = 'butt';
        this.imageSmoothingEnabled = true; this.shadowColor = 'rgba(0,0,0,0)'; this.shadowBlur = 0; this.shadowOffsetX = 0; this.shadowOffsetY = 0;
        this._stack = []; this._tx = [1, 0, 0, 1, 0, 0]; this._path = []; this._clip = null;
    };
    CRC.save = function () {
        this._stack.push([this.fillStyle, this.strokeStyle, this.globalAlpha, this.globalCompositeOperation, this.font, this.textAlign, this.textBaseline, this.lineWidth, this.lineJoin, this._tx.slice(), this._clip, this.imageSmoothingEnabled]);
    };
    CRC.restore = function () {
        var s = this._stack.pop();
        if (!s) return;
        this.fillStyle = s[0]; this.strokeStyle = s[1]; this.globalAlpha = s[2]; this.globalCompositeOperation = s[3]; this.font = s[4]; this.textAlign = s[5]; this.textBaseline = s[6]; this.lineWidth = s[7]; this.lineJoin = s[8]; this._tx = s[9]; this._clip = s[10]; this.imageSmoothingEnabled = s[11];
    };
    CRC.setTransform = function (a, b, c, d, e, f) { this._tx = [a, b, c, d, e, f]; };
    CRC.resetTransform = function () { this._tx = [1, 0, 0, 1, 0, 0]; };
    CRC.transform = function (a, b, c, d, e, f) { var t = this._tx; this._tx = [t[0] * a + t[2] * b, t[1] * a + t[3] * b, t[0] * c + t[2] * d, t[1] * c + t[3] * d, t[0] * e + t[2] * f + t[4], t[1] * e + t[3] * f + t[5]]; };
    CRC.translate = function (x, y) { this._tx[4] += this._tx[0] * x + this._tx[2] * y; this._tx[5] += this._tx[1] * x + this._tx[3] * y; };
    CRC.scale = function (x, y) { this._tx[0] *= x; this._tx[1] *= x; this._tx[2] *= y; this._tx[3] *= y; };
    CRC.rotate = function () {};
    CRC._pt = function (x, y) { var t = this._tx; return [t[0] * x + t[2] * y + t[4], t[1] * x + t[3] * y + t[5]]; };
    CRC._rect = function (x, y, w, h) { var p = this._pt(x, y); return [p[0], p[1], w * this._tx[0], h * this._tx[3]]; };
    CRC._clipArgs = function () { return this._clip ? this._clip : []; };
    CRC.fillRect = function (x, y, w, h) {
        var r = this._rect(x, y, w, h), id = this.canvas._csId, f = this.fillStyle;
        if (f instanceof CanvasGradient) {
            var a = this._pt(f.x0, f.y0), b = this._pt(f.x1, f.y1);
            cs('grad', id, r[0], r[1], r[2], r[3], a[0], a[1], b[0], b[1], f.stops, this.globalAlpha, this.globalCompositeOperation);
        } else if (f instanceof CanvasPattern) {
            var src = srcOf(f.img);
            if (src) for (var yy = 0; yy < r[3]; yy += src[3]) for (var xx = 0; xx < r[2]; xx += src[2]) cs('draw', id, src[0], src[1], 0, 0, Math.min(src[2], r[2] - xx), Math.min(src[3], r[3] - yy), r[0] + xx, r[1] + yy, Math.min(src[2], r[2] - xx), Math.min(src[3], r[3] - yy), this.globalAlpha, this.globalCompositeOperation, false);
        } else {
            var args = ['fill', id, r[0], r[1], r[2], r[3], String(f), this.globalAlpha, this.globalCompositeOperation].concat(this._clipArgs());
            cs.apply(null, args);
        }
    };
    CRC.clearRect = function (x, y, w, h) { var r = this._rect(x, y, w, h); cs('clear', this.canvas._csId, r[0], r[1], r[2], r[3]); };
    CRC.strokeRect = function (x, y, w, h) {
        var l = this.lineWidth, s = this.fillStyle; this.fillStyle = this.strokeStyle;
        this.fillRect(x - l / 2, y - l / 2, w + l, l); this.fillRect(x - l / 2, y + h - l / 2, w + l, l);
        this.fillRect(x - l / 2, y + l / 2, l, h - l); this.fillRect(x + w - l / 2, y + l / 2, l, h - l);
        this.fillStyle = s;
    };
    CRC.drawImage = function (img, a, b, c, d, e, f, g, h) {
        var src = srcOf(img);
        if (!src) return;
        var sx, sy, sw, sh, dx, dy, dw, dh;
        if (arguments.length <= 3) { sx = 0; sy = 0; sw = src[2]; sh = src[3]; dx = a; dy = b; dw = sw; dh = sh; }
        else if (arguments.length <= 5) { sx = 0; sy = 0; sw = src[2]; sh = src[3]; dx = a; dy = b; dw = c; dh = d; }
        else { sx = a; sy = b; sw = c; sh = d; dx = e; dy = f; dw = g; dh = h; }
        var r = this._rect(dx, dy, dw, dh);
        var args = ['draw', this.canvas._csId, src[0], src[1], sx, sy, sw, sh, r[0], r[1], r[2], r[3], this.globalAlpha, this.globalCompositeOperation, this.imageSmoothingEnabled].concat(this._clipArgs());
        cs.apply(null, args);
    };
    CRC.createLinearGradient = function (x0, y0, x1, y1) { return new CanvasGradient(x0, y0, x1, y1); };
    CRC.createRadialGradient = function (x0, y0, r0, x1, y1, r1) { return new CanvasGradient(x0, y0 - r1, x1, y1 + r1); };
    CRC.createPattern = function (img) { return new CanvasPattern(img); };
    CRC.beginPath = function () { this._path = []; };
    CRC.closePath = function () {};
    CRC.moveTo = function (x, y) { this._path.push(['m', x, y]); };
    CRC.lineTo = function (x, y) { this._path.push(['l', x, y]); };
    CRC.rect = function (x, y, w, h) { this._path.push(['r', x, y, w, h]); };
    CRC.arc = function (x, y, r) { this._path.push(['a', x, y, r]); };
    CRC.arcTo = function () {};
    CRC.quadraticCurveTo = function (cx, cy, x, y) { this._path.push(['l', x, y]); };
    CRC.bezierCurveTo = function (a, b, c, d, x, y) { this._path.push(['l', x, y]); };
    CRC.ellipse = function (x, y, rx, ry) { this._path.push(['a', x, y, Math.max(rx, ry)]); };
    CRC.fill = function () {
        for (var i = 0; i < this._path.length; i++) {
            var p = this._path[i];
            if (p[0] === 'r') this.fillRect(p[1], p[2], p[3], p[4]);
            else if (p[0] === 'a') { var c = this._pt(p[1], p[2]); cs('circle', this.canvas._csId, c[0], c[1], p[3] * this._tx[0], String(this.fillStyle), this.globalAlpha); }
        }
        // Polygons: fill their bounding box when axis aligned (window frames, gauges).
        var pts = this._path.filter(function (p) { return p[0] === 'm' || p[0] === 'l'; });
        if (pts.length >= 3) {
            var xs = pts.map(function (p) { return p[1]; }), ys = pts.map(function (p) { return p[2]; });
            var x0 = Math.min.apply(null, xs), x1 = Math.max.apply(null, xs), y0 = Math.min.apply(null, ys), y1 = Math.max.apply(null, ys);
            if (pts.length === 4 || pts.length === 5) this.fillRect(x0, y0, x1 - x0, y1 - y0);
        }
    };
    CRC.stroke = function () {
        var l = this.lineWidth, s = this.fillStyle; this.fillStyle = this.strokeStyle;
        for (var i = 1; i < this._path.length; i++) {
            var a = this._path[i - 1], b = this._path[i];
            if (b[0] !== 'l') continue;
            this.fillRect(Math.min(a[1], b[1]) - l / 2, Math.min(a[2], b[2]) - l / 2, Math.abs(b[1] - a[1]) + l, Math.abs(b[2] - a[2]) + l);
        }
        this.fillStyle = s;
    };
    CRC.clip = function () {
        var r = this._path.filter(function (p) { return p[0] === 'r'; })[0];
        if (r) { var q = this._rect(r[1], r[2], r[3], r[4]); this._clip = q; }
    };
    CRC.isPointInPath = function () { return false; };
    CRC._text = function (text, x, y, maxWidth, stroke) {
        var f = parseFont(this.font);
        var p = this._pt(x, y);
        var color = stroke ? this.strokeStyle : this.fillStyle;
        if (color instanceof CanvasGradient) color = color.stops[1] || '#ffffff';
        cs('text', this.canvas._csId, String(text), p[0], p[1], __fontFamilies(f.family), Math.round(f.size * this._tx[3]), String(color), this.globalAlpha, this.textAlign, this.textBaseline, maxWidth || 0, stroke ? this.lineWidth : 0);
    };
    CRC.fillText = function (t, x, y, w) { this._text(t, x, y, w, false); };
    CRC.strokeText = function (t, x, y, w) { if (this.lineWidth > 0) this._text(t, x, y, w, true); };
    CRC.measureText = function (t) {
        var f = parseFont(this.font);
        var w = cs('measure', __fontFamilies(f.family), Math.round(f.size), String(t));
        return { width: w, actualBoundingBoxAscent: f.size * 0.8, actualBoundingBoxDescent: f.size * 0.2, fontBoundingBoxAscent: f.size * 0.8, fontBoundingBoxDescent: f.size * 0.2 };
    };
    CRC.getImageData = function (x, y, w, h) {
        var buf = cs('getPixels', this.canvas._csId, x, y, w, h);
        return new ImageData(new Uint8ClampedArray(buf), w, h);
    };
    CRC.putImageData = function (img, x, y) {
        var d = img.data;
        cs('putPixels', this.canvas._csId, x, y, img.width, img.height, d.buffer.slice(d.byteOffset, d.byteOffset + d.byteLength));
    };
    CRC.createImageData = function (w, h) { return new ImageData(new Uint8ClampedArray(w * h * 4), w, h); };
    CRC.setLineDash = function () {};
    CRC.getLineDash = function () { return []; };
    global.CanvasRenderingContext2D = CanvasRenderingContext2D;
    global.CanvasGradient = CanvasGradient;
    global.ImageData = function (data, w, h) {
        if (typeof data === 'number') { h = w; w = data; data = new Uint8ClampedArray(w * h * 4); }
        this.data = data; this.width = w; this.height = h;
    };

    // ---- fonts ------------------------------------------------------------------
    var fontFiles = {};
    global.__fontFamilies = function (family) {
        var names = String(family).split(',').map(function (s) { return s.trim().replace(/^['"]|['"]$/g, ''); });
        var out = [];
        names.forEach(function (n) { out.push(n); if (fontFiles[n]) out.push(fontFiles[n]); });
        return out.join(',');
    };
    global.FontFace = function (family, source) {
        this.family = family;
        this.status = 'loaded';
        var m = /url\(["']?([^"')]+)["']?\)/.exec(String(source));
        if (m) fontFiles[family] = m[1].split('/').pop().replace(/\.[^.]*$/, '');
        this.loaded = Promise.resolve(this);
    };
    global.FontFace.prototype.load = function () { return Promise.resolve(this); };
    // CSS @font-face rules from gamefont.css (MV).
    (function () {
        var css = cs('read', 'fonts/gamefont.css', 'text');
        if (!css) return;
        var re = /@font-face\s*{([^}]*)}/g, m;
        while ((m = re.exec(css))) {
            var fam = /font-family\s*:\s*['"]?([^;'"]+)['"]?/.exec(m[1]);
            var url = /url\(["']?([^"')]+)["']?\)/.exec(m[1]);
            if (fam && url) fontFiles[fam[1].trim()] = url[1].split('/').pop().replace(/\.[^.]*$/, '');
        }
    })();

    // ---- images --------------------------------------------------------------
    var blobs = {}, nextBlob = 1;
    global.Blob = function (parts, opts) {
        var total = 0, list = [];
        (parts || []).forEach(function (p) {
            var u8 = p instanceof ArrayBuffer ? new Uint8Array(p) : (p && p.buffer ? new Uint8Array(p.buffer, p.byteOffset, p.byteLength) : new Uint8Array(0));
            list.push(u8); total += u8.length;
        });
        var out = new Uint8Array(total), o = 0;
        list.forEach(function (u) { out.set(u, o); o += u.length; });
        this._buf = out.buffer;
        this.size = total;
        this.type = (opts && opts.type) || '';
    };
    global.URL = global.webkitURL = {
        createObjectURL: function (b) { var k = 'blob:crysirror/' + (nextBlob++); blobs[k] = b; return k; },
        revokeObjectURL: function (k) { delete blobs[k]; }
    };
    function Image(w, h) {
        Element.call(this, 'img');
        this._src = '';
        this.width = w || 0; this.height = h || 0; this.naturalWidth = 0; this.naturalHeight = 0;
        this.complete = false;
        this.crossOrigin = null;
    }
    Image.prototype = Object.create(Element.prototype);
    Object.defineProperty(Image.prototype, 'src', {
        get: function () { return this._src; },
        set: function (v) {
            var self = this;
            this._src = v;
            this.complete = false;
            global.setTimeout(function () {
                var r = null;
                if (String(v).indexOf('blob:') === 0) { var b = blobs[v]; r = b ? cs('image', b._buf) : null; }
                else if (String(v).indexOf('data:') === 0) { r = cs('image', __dataUrl(v)); }
                else r = cs('image', v);
                if (!r) { cs('log', 2, 'image not found: ' + v); self.dispatchEvent(new Event('error')); return; }
                self._csImage = r[0]; self.width = self.naturalWidth = r[1]; self.height = self.naturalHeight = r[2];
                self.complete = true;
                self.dispatchEvent(new Event('load'));
            }, 0);
        }
    });
    Image.prototype.decode = function () { return Promise.resolve(); };
    global.Image = global.HTMLImageElement = Image;
    global.__dataUrl = function (url) {
        var m = /^data:[^;,]*(;base64)?,(.*)$/.exec(url);
        if (!m) return new ArrayBuffer(0);
        var bin = m[1] ? atob(m[2]) : decodeURIComponent(m[2]);
        var u = new Uint8Array(bin.length);
        for (var i = 0; i < bin.length; i++) u[i] = bin.charCodeAt(i) & 255;
        return u.buffer;
    };
    var B64 = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/';
    global.btoa = function (s) {
        var out = '', i = 0;
        while (i < s.length) {
            var a = s.charCodeAt(i++), b = s.charCodeAt(i++), c = s.charCodeAt(i++);
            var n = (a << 16) | ((b || 0) << 8) | (c || 0);
            out += B64[(n >> 18) & 63] + B64[(n >> 12) & 63] + (isNaN(b) ? '=' : B64[(n >> 6) & 63]) + (isNaN(c) ? '=' : B64[n & 63]);
        }
        return out;
    };
    global.atob = function (s) {
        s = String(s).replace(/[^A-Za-z0-9+/]/g, '');
        var out = '', buf = 0, bits = 0;
        for (var i = 0; i < s.length; i++) {
            buf = (buf << 6) | B64.indexOf(s[i]); bits += 6;
            if (bits >= 8) { bits -= 8; out += String.fromCharCode((buf >> bits) & 255); }
        }
        return out;
    };

    // ---- media elements ------------------------------------------------------
    function Audio(src) {
        Element.call(this, 'audio');
        this.volume = 1; this.loop = false; this.currentTime = 0; this.paused = true; this.duration = 0; this.readyState = 0;
        if (src) this.src = src;
    }
    Audio.prototype = Object.create(Element.prototype);
    Audio.prototype.canPlayType = function (t) { return /ogg|wav|mp4|m4a|aac|mpeg/.test(t) ? 'probably' : ''; };
    Audio.prototype.play = function () { this.paused = false; return Promise.resolve(); };
    Audio.prototype.pause = function () { this.paused = true; };
    Audio.prototype.load = function () {};
    global.Audio = global.HTMLAudioElement = Audio;
    function HTMLVideoElement() { Element.call(this, 'video'); this.paused = true; this.currentTime = 0; this.volume = 1; }
    HTMLVideoElement.prototype = Object.create(Element.prototype);
    HTMLVideoElement.prototype.canPlayType = function () { return ''; };
    HTMLVideoElement.prototype.play = function () { var s = this; global.setTimeout(function () { s.dispatchEvent(new Event('ended')); }, 0); return Promise.resolve(); };
    HTMLVideoElement.prototype.pause = function () {};
    HTMLVideoElement.prototype.load = function () {};
    global.HTMLVideoElement = HTMLVideoElement;

    // ---- requests --------------------------------------------------------------
    function XMLHttpRequest() {
        EventTargetMixin(this);
        this.readyState = 0; this.status = 0; this.responseType = ''; this.response = null; this.responseText = '';
    }
    XMLHttpRequest.prototype.open = function (method, url, async) { this._url = url; this._async = async !== false; this.readyState = 1; };
    XMLHttpRequest.prototype.overrideMimeType = function () {};
    XMLHttpRequest.prototype.setRequestHeader = function () {};
    XMLHttpRequest.prototype.getResponseHeader = function () { return null; };
    XMLHttpRequest.prototype.getAllResponseHeaders = function () { return ''; };
    XMLHttpRequest.prototype.abort = function () {};
    XMLHttpRequest.prototype.send = function () {
        var self = this;
        function finish() {
            var bin = self.responseType === 'arraybuffer' || self.responseType === 'blob';
            var data = String(self._url).indexOf('data:') === 0 ? __dataUrl(self._url) : cs('read', self._url, bin ? 'bytes' : 'text');
            self.readyState = 4;
            if (data === null) {
                self.status = 404;
                self.dispatchEvent(new Event('readystatechange'));
                self.dispatchEvent(new Event('error'));
                self.dispatchEvent(new Event('loadend'));
                return;
            }
            self.status = 200;
            if (self.responseType === 'json') { try { self.response = JSON.parse(data); } catch (e) { self.response = null; } }
            else if (self.responseType === 'blob') { self.response = new Blob([data]); }
            else { self.response = data; if (!bin) self.responseText = data; }
            self.dispatchEvent(new Event('readystatechange'));
            self.dispatchEvent(new Event('load'));
            self.dispatchEvent(new Event('loadend'));
        }
        if (this._async) global.setTimeout(finish, 0); else finish();
    };
    global.XMLHttpRequest = XMLHttpRequest;
    global.fetch = function (url) {
        return new Promise(function (resolve, reject) {
            global.setTimeout(function () {
                var bytes = cs('read', url, 'bytes');
                if (bytes === null) { resolve({ ok: false, status: 404, json: function () { return Promise.reject(new Error('404')); }, text: function () { return Promise.resolve(''); }, arrayBuffer: function () { return Promise.resolve(new ArrayBuffer(0)); } }); return; }
                var text = function () { return cs('read', url, 'text'); };
                resolve({ ok: true, status: 200, url: url, arrayBuffer: function () { return Promise.resolve(bytes); }, text: function () { return Promise.resolve(text()); }, json: function () { return Promise.resolve(JSON.parse(text())); }, blob: function () { return Promise.resolve(new Blob([bytes])); } });
            }, 0);
        });
    };

    // ---- storage --------------------------------------------------------------
    var keys = {};
    global.localStorage = {
        getItem: function (k) { var v = cs('storageGet', k); if (v !== null) keys[k] = 1; return v; },
        setItem: function (k, v) { keys[k] = 1; cs('storageSet', k, String(v)); },
        removeItem: function (k) { delete keys[k]; cs('storageRemove', k); },
        clear: function () {},
        key: function (i) { return Object.keys(keys)[i] || null; },
        get length() { return Object.keys(keys).length; }
    };
    global.sessionStorage = { getItem: function () { return null; }, setItem: function () {}, removeItem: function () {} };
    global.indexedDB = undefined;

    // ---- environment ----------------------------------------------------------
    global.navigator = {
        userAgent: 'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/96.0 Safari/537.36 CrySirror',
        platform: 'Win32', language: 'ja-JP', languages: ['ja-JP', 'en-US'], maxTouchPoints: 0, onLine: true, standalone: false, vendor: 'CrySirror',
        getGamepads: function () { return []; }, vibrate: function () {}, hardwareConcurrency: 4,
        serviceWorker: undefined
    };
    global.location = { href: 'file:///index.html', protocol: 'file:', host: '', hostname: '', pathname: '/index.html', search: '', hash: '', origin: 'file://', reload: function () { cs('log', 2, 'location.reload ignored'); } };
    global.history = { pushState: function () {}, replaceState: function () {} };
    global.screen = { width: 1920, height: 1080, availWidth: 1920, availHeight: 1080, orientation: { type: 'landscape-primary', angle: 0 } };
    global.devicePixelRatio = 1;
    global.innerWidth = 816; global.innerHeight = 624; global.outerWidth = 816; global.outerHeight = 624;
    global.scrollX = 0; global.scrollY = 0; global.pageXOffset = 0; global.pageYOffset = 0;
    global.getComputedStyle = function () { return { getPropertyValue: function () { return ''; } }; };
    global.matchMedia = function () { return { matches: false, addListener: function () {}, removeListener: function () {}, addEventListener: function () {} }; };
    global.scrollTo = function () {};
    global.focus = function () {};
    global.close = function () { __closed = true; };
    global.open = function () { return null; };
    global.nw = undefined;
    global.TextEncoder = function () {};
    global.TextEncoder.prototype.encode = function (s) { s = unescape(encodeURIComponent(String(s))); var u = new Uint8Array(s.length); for (var i = 0; i < s.length; i++) u[i] = s.charCodeAt(i); return u; };
    global.TextDecoder = function () {};
    global.TextDecoder.prototype.decode = function (u) { if (!u) return ''; u = u instanceof ArrayBuffer ? new Uint8Array(u) : u; var s = ''; for (var i = 0; i < u.length; i++) s += String.fromCharCode(u[i]); try { return decodeURIComponent(escape(s)); } catch (e) { return s; } };
    global.WebAssembly = undefined;
    global.Worker = undefined;
    global.MutationObserver = function () { this.observe = function () {}; this.disconnect = function () {}; };
    global.ResizeObserver = global.MutationObserver;
    global.IntersectionObserver = global.MutationObserver;

    // ---- input --------------------------------------------------------------------
    var KEYS = [ // [bit index, keyCode, key]
        [0, 13, 'Enter'], [1, 32, ' '], [2, 37, 'ArrowLeft'], [3, 39, 'ArrowRight'], [4, 38, 'ArrowUp'], [5, 40, 'ArrowDown'], [6, 9, 'Tab'],
        [7, 87, 'w'], [8, 65, 'a'], [9, 83, 's'], [10, 68, 'd'], [11, 16, 'Shift'], [12, 17, 'Control'], [13, 69, 'e'], [14, 81, 'q'], [15, 70, 'f'],
        [18, 82, 'r'], [19, 27, 'Escape'], [20, 8, 'Backspace'], [21, 36, 'Home'], [22, 35, 'End'], [23, 33, 'PageUp'], [24, 34, 'PageDown'],
        [25, 48, '0'], [26, 49, '1'], [27, 50, '2'], [28, 51, '3'], [29, 52, '4'], [30, 53, '5'], [31, 54, '6'], [32, 55, '7'], [33, 56, '8'], [34, 57, '9'],
        [35, 112, 'F1'], [36, 113, 'F2'], [37, 114, 'F3'], [38, 115, 'F4'], [39, 116, 'F5'], [40, 117, 'F6'], [41, 118, 'F7'], [42, 119, 'F8'], [43, 120, 'F9'], [44, 121, 'F10'], [45, 122, 'F11'], [46, 123, 'F12'],
        [49, 67, 'c'], [50, 76, 'l'], [52, 90, 'z'], [53, 45, 'Insert'], [54, 18, 'Alt'], [55, 46, 'Delete'], [56, 72, 'h'], [57, 73, 'i'], [58, 74, 'j'], [59, 77, 'm'], [60, 86, 'v'], [61, 84, 't'], [62, 66, 'b'], [63, 78, 'n']
    ];
    var prevDown = [0, 0], prevMouse = false, mouse = [0, 0], pendingUp = [];
    function bit(lo, hi, i) { return i < 32 ? (lo >>> i) & 1 : (hi >>> (i - 32)) & 1; }
    function keyEvent(type, k) {
        var ev = new Event(type, { keyCode: k[1], which: k[1], key: k[2], code: k[2], repeat: false, ctrlKey: false, shiftKey: false, altKey: false, metaKey: false });
        global.dispatchEvent(ev);
        document.dispatchEvent(ev);
    }
    function pollInput() {
        var s = cs('input');
        var lo = s[0], hi = s[1], plo = s[2], phi = s[3];
        // A key pressed and released between two frames is held for one
        // frame, since the engine polls key state once per update.
        var ups = pendingUp; pendingUp = [];
        ups.forEach(function (k) { if (!bit(lo, hi, k[0])) keyEvent('keyup', k); });
        for (var i = 0; i < KEYS.length; i++) {
            var k = KEYS[i];
            var now = bit(lo, hi, k[0]), was = bit(prevDown[0], prevDown[1], k[0]), edge = bit(plo, phi, k[0]);
            if ((now && !was) || (edge && !was)) keyEvent('keydown', k);
            if (!now && was) keyEvent('keyup', k);
            else if (edge && !now && !was) pendingUp.push(k);
        }
        prevDown = [lo, hi];
        var m = bit(lo, hi, 16) || bit(plo, phi, 16);
        var x = s[4], y = s[5];
        var mouseEv = function (type) {
            var ev = new Event(type, { pageX: x, pageY: y, clientX: x, clientY: y, button: 0, buttons: m ? 1 : 0, layerX: x, layerY: y });
            document.dispatchEvent(ev); global.dispatchEvent(ev);
        };
        if (x !== mouse[0] || y !== mouse[1]) mouseEv('mousemove');
        if (m && !prevMouse) mouseEv('mousedown');
        if (!m && prevMouse) mouseEv('mouseup');
        if (bit(plo, phi, 16) && prevMouse === false && !bit(lo, hi, 16)) mouseEv('mouseup');
        prevMouse = !!bit(lo, hi, 16);
        mouse = [x, y];
    }

    // ---- main loop ------------------------------------------------------------
    var __closed = false;
    global.__crysirror_frame_presented = false;
    global.__crysirror_start = function () {
        document.dispatchEvent(new Event('DOMContentLoaded'));
        document.readyState = 'complete';
        global.dispatchEvent(new Event('load'));
    };
    global.__crysirror_loop = function () {
        if (__closed) throw new Error('session closed');
        pollInput();
        var due = timers.filter(function (t) { return t.at <= frameTime; });
        for (var i = 0; i < due.length; i++) {
            var t = due[i];
            if (t.every) t.at = frameTime + t.every; else global.clearTimeout(t.id);
            try { if (typeof t.fn === 'function') t.fn.apply(null, t.args); else (0, eval)(String(t.fn)); } catch (e) { __report(e, 'timer'); }
        }
        // Zero-delay timers queued by the callbacks above run in this frame too.
        for (var guard = 0; guard < 8; guard++) {
            var more = timers.filter(function (t) { return t.at <= frameTime && !t.every; });
            if (!more.length) break;
            more.forEach(function (t) { global.clearTimeout(t.id); try { t.fn.apply(null, t.args); } catch (e) { __report(e, 'timer'); } });
        }
        var q = rafQueue; rafQueue = [];
        global.__crysirror_frame_presented = false;
        for (var j = 0; j < q.length; j++) { try { q[j].cb(frameTime); } catch (e) { __report(e, 'animation frame'); } }
        if (!global.__crysirror_frame_presented) cs('tick');
        frameTime += 1000 / 60;
    };
})(this);
