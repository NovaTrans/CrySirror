// SPDX-License-Identifier: MPL-2.0
// Web Audio for web engines (RPG Maker MV/MZ, Visual Novel Maker): decoded buffers are registered with the host,
// buffer sources play on host channels, and gain/panner nodes become channel
// gain, fades and pan.
(function (global) {
    'use strict';
    var cs = __cs;
    var nextChannel = 1, active = [];
    // Assigning `value` applies at once, as Web Audio does when no
    // automation is scheduled (VNM's ENGINE sets volumes and fades so).
    function AudioParam(node, value) { this._node = node; this._value = value; this.defaultValue = value; }
    Object.defineProperty(AudioParam.prototype, 'value', {
        get: function () { return this._value; },
        set: function (v) { if (v === this._value) return; this._value = v; this._node._changed(0); }
    });
    AudioParam.prototype.setValueAtTime = function (v) { this._value = v; this._node._changed(0); return this; };
    AudioParam.prototype.linearRampToValueAtTime = function (v, t) { this._value = v; this._node._changed(Math.max(0, t - performance.now() / 1000)); return this; };
    AudioParam.prototype.exponentialRampToValueAtTime = AudioParam.prototype.linearRampToValueAtTime;
    AudioParam.prototype.setTargetAtTime = function (v, t, c) { this._value = v; this._node._changed(c || 0); return this; };
    AudioParam.prototype.cancelScheduledValues = function () { return this; };
    AudioParam.prototype.cancelAndHoldAtTime = function () { return this; };
    function Node(ctx) { this.context = ctx; this._outputs = []; this._inputs = []; }
    Node.prototype.connect = function (n) { if (n && this._outputs.indexOf(n) < 0) { this._outputs.push(n); n._inputs.push(this); } return n; };
    Node.prototype.disconnect = function () { var self = this; this._outputs.forEach(function (o) { var i = o._inputs.indexOf(self); if (i >= 0) o._inputs.splice(i, 1); }); this._outputs = []; };
    Node.prototype._changed = function (fade) {
        // Re-apply gains to every playing source downstream of this node.
        var self = this;
        active.forEach(function (s) { if (s._reaches(self)) cs('audio', 'gain', s._channel, s._gain(), fade); });
    };
    function GainNode(ctx) { Node.call(this, ctx); this.gain = new AudioParam(this, 1); }
    GainNode.prototype = Object.create(Node.prototype);
    function PannerNode(ctx) { Node.call(this, ctx); this._x = 0; this.panningModel = 'equalpower'; this.positionX = new AudioParam(this, 0); }
    PannerNode.prototype = Object.create(Node.prototype);
    PannerNode.prototype.setPosition = function (x) { this._x = x; this.positionX.value = x; };
    function StereoPannerNode(ctx) { Node.call(this, ctx); this.pan = new AudioParam(this, 0); }
    StereoPannerNode.prototype = Object.create(Node.prototype);
    function BufferSource(ctx) {
        Node.call(this, ctx);
        this.buffer = null; this.loop = false; this.loopStart = 0; this.loopEnd = 0; this.onended = null;
        this.playbackRate = new AudioParam(this, 1);
        this._channel = 0;
    }
    BufferSource.prototype = Object.create(Node.prototype);
    BufferSource.prototype._walk = function (f) {
        var seen = [], stack = [this];
        while (stack.length) { var n = stack.pop(); if (seen.indexOf(n) >= 0) continue; seen.push(n); f(n); stack.push.apply(stack, n._outputs); }
    };
    BufferSource.prototype._reaches = function (node) { var r = false; this._walk(function (n) { if (n === node) r = true; }); return r; };
    BufferSource.prototype._gain = function () {
        var g = 1, seen = [], n = this;
        while (n && seen.indexOf(n) < 0) { seen.push(n); if (n.gain) g *= n.gain.value; n = n._outputs[0]; }
        return g;
    };
    BufferSource.prototype._pan = function () {
        var p = 0;
        this._walk(function (n) { if (n instanceof PannerNode) p = n._x; else if (n instanceof StereoPannerNode) p = n.pan.value; });
        return Math.max(-1, Math.min(1, p));
    };
    BufferSource.prototype.start = function (when, offset) {
        if (!this.buffer) return;
        this._channel = 100 + (nextChannel++ % 64);
        var b = this.buffer;
        cs('audio', 'play', this._channel, b._csId, this.loop, this.loopStart || 0, this.loopEnd || 0, this.playbackRate.value || 1, this._gain(), this._pan(), offset || 0, this.loop ? 0 : 1);
        active.push(this);
        var self = this;
        if (!this.loop && b.duration > 0) {
            setTimeout(function () { self._finish(); }, (b.duration - (offset || 0)) * 1000 / (self.playbackRate.value || 1));
        }
    };
    BufferSource.prototype._finish = function () {
        var i = active.indexOf(this);
        if (i >= 0) active.splice(i, 1);
        if (typeof this.onended === 'function') { try { this.onended(); } catch (e) { __report(e, 'audio ended'); } }
    };
    BufferSource.prototype.stop = function () {
        var i = active.indexOf(this);
        if (i >= 0) { active.splice(i, 1); cs('audio', 'stop', this._channel); }
    };
    BufferSource.prototype.addEventListener = function (t, f) { if (t === 'ended') this.onended = f; };
    BufferSource.prototype.removeEventListener = function () {};
    function AudioBuffer(id, rate, length) { this._csId = id; this.sampleRate = rate; this.length = length; this.duration = rate ? length / rate : 0; this.numberOfChannels = 2; }
    AudioBuffer.prototype.getChannelData = function () { return new Float32Array(0); };
    function AudioContext() {
        this.destination = new Node(this);
        this.state = 'running';
        this.sampleRate = 44100;
        this.listener = { setPosition: function () {}, positionX: { value: 0 } };
    }
    Object.defineProperty(AudioContext.prototype, 'currentTime', { get: function () { return performance.now() / 1000; } });
    AudioContext.prototype.createGain = function () { return new GainNode(this); };
    AudioContext.prototype.createPanner = function () { return new PannerNode(this); };
    AudioContext.prototype.createStereoPanner = function () { return new StereoPannerNode(this); };
    AudioContext.prototype.createBufferSource = function () { return new BufferSource(this); };
    AudioContext.prototype.createBuffer = function (ch, len, rate) { return new AudioBuffer(0, rate, len); };
    AudioContext.prototype.createScriptProcessor = function () { return new Node(this); };
    AudioContext.prototype.createDynamicsCompressor = function () { return new Node(this); };
    AudioContext.prototype.createAnalyser = function () { var n = new Node(this); n.getByteFrequencyData = function () {}; return n; };
    AudioContext.prototype.resume = function () { this.state = 'running'; return Promise.resolve(); };
    AudioContext.prototype.suspend = function () { return Promise.resolve(); };
    AudioContext.prototype.close = function () { return Promise.resolve(); };
    AudioContext.prototype.decodeAudioData = function (data, ok, fail) {
        var buf = data instanceof ArrayBuffer ? data : data.buffer;
        var r = cs('audioRegister', buf);
        var ab = new AudioBuffer(r[0], r[1], r[2]);
        return new Promise(function (resolve) {
            setTimeout(function () { if (ok) ok(ab); resolve(ab); }, 0);
        });
    };
    AudioContext.prototype.addEventListener = function () {};
    global.AudioContext = global.webkitAudioContext = AudioContext;
    global.OfflineAudioContext = AudioContext;
    global.AudioBuffer = AudioBuffer;
})(this);
