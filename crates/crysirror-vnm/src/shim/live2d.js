// SPDX-License-Identifier: MPL-2.0
// CrySirror's stand-in for the Live2D libraries of a Visual Novel Maker page
// (live2dcubismcore.min.js + live2dframework.js for Cubism 4,
// live2d(_21).min.js + Live2DFramework(_21).js for Cubism 2.1), evaluated
// before the page scripts. It provides the framework classes and members
// ENGINE.js calls, with the model data, evaluation, motions, physics, pose,
// eye blink, breath and drag smoothing in crysirror-puppet-live2d behind
// `l2d(...)`; drawing goes through gl.js (`Graphics._live2dDraw`).
(function (global) {
    'use strict';
    var cs = __cs;
    function l2d() { return cs.apply(null, ['l2d'].concat(Array.prototype.slice.call(arguments))); }
    function json(v) { return typeof v === 'string' ? JSON.parse(v) : v; }
    // Framework ids are their strings here.
    function idOf(id) { return id && typeof id === 'object' ? (id._id !== undefined ? id._id : String(id)) : String(id); }

    // ---- csm containers -----------------------------------------------------
    function csmVector(n) { this._v = []; }
    csmVector.prototype = {
        pushBack: function (v) { this._v.push(v); }, at: function (i) { return this._v[i]; }, get: function (i) { return this._v[i]; },
        set: function (i, v) { this._v[i] = v; }, getSize: function () { return this._v.length; }, clear: function () { this._v.length = 0; },
        prepareCapacity: function () {}, updateSize: function (n) { this._v.length = n; }, remove: function (i) { this._v.splice(i, 1); }
    };
    function csmMap() { this._m = {}; this._keys = []; }
    csmMap.prototype = {
        setValue: function (k, v) { if (!(k in this._m)) this._keys.push(k); this._m[k] = v; },
        getValue: function (k) { return this._m[k]; }, isExist: function (k) { return k in this._m; },
        getSize: function () { return this._keys.length; }, appendKey: function (k) { this.setValue(k, undefined); }
    };

    // ---- framework -------------------------------------------------------------
    var started = false, initialized = false;
    var CubismFramework = {
        startUp: function () { started = true; return true; }, initialize: function () { initialized = true; },
        dispose: function () { initialized = false; }, cleanUp: function () { started = false; },
        isStarted: function () { return started; }, isInitialized: function () { return initialized; },
        getIdManager: function () { return { getId: function (s) { return idOf(s); }, isExist: function () { return true; } }; }
    };
    var defaultIds = { HitAreaPrefix: 'HitArea', HitAreaHead: 'Head', HitAreaBody: 'Body', PartsIdCore: 'Parts01Core', PartsArmPrefix: 'Parts01Arm_', PartsArmLPrefix: 'Parts01ArmL_', PartsArmRPrefix: 'Parts01ArmR_' };
    ['ParamAngleX', 'ParamAngleY', 'ParamAngleZ', 'ParamEyeLOpen', 'ParamEyeLSmile', 'ParamEyeROpen', 'ParamEyeRSmile', 'ParamEyeBallX', 'ParamEyeBallY', 'ParamEyeBallForm',
        'ParamBrowLY', 'ParamBrowRY', 'ParamBrowLX', 'ParamBrowRX', 'ParamBrowLAngle', 'ParamBrowRAngle', 'ParamBrowLForm', 'ParamBrowRForm', 'ParamMouthForm', 'ParamMouthOpenY',
        'ParamCheek', 'ParamBodyAngleX', 'ParamBodyAngleY', 'ParamBodyAngleZ', 'ParamBreath', 'ParamArmLA', 'ParamArmRA', 'ParamArmLB', 'ParamArmRB', 'ParamHandL', 'ParamHandR',
        'ParamHairFront', 'ParamHairSide', 'ParamHairBack', 'ParamHairFluffy', 'ParamShoulderY', 'ParamBustX', 'ParamBustY', 'ParamBaseX', 'ParamBaseY'].forEach(function (k) { defaultIds[k] = k; });

    // ---- model3.json -------------------------------------------------------------
    function text(buffer) {
        var b = new Uint8Array(buffer), start = b[0] === 0xef && b[1] === 0xbb && b[2] === 0xbf ? 3 : 0, s = '';
        for (var i = start; i < b.length; i++) s += String.fromCharCode(b[i]);
        try { return decodeURIComponent(escape(s)); } catch (e) { return s; }
    }
    function CubismModelSettingJson(buffer) {
        this._json = JSON.parse(text(buffer));
        var refs = this._json.FileReferences || {};
        this._refs = refs;
        this._groups = refs.Motions ? Object.keys(refs.Motions) : [];
    }
    var S = CubismModelSettingJson.prototype;
    function group(json, name) {
        var g = (json.Groups || []).filter(function (x) { return x.Name === name; })[0];
        return g ? g.Ids || [] : [];
    }
    S.getModelFileName = function () { return this._refs.Moc || ''; };
    S.getTextureCount = function () { return (this._refs.Textures || []).length; };
    S.getTextureDirectory = function () { return ''; };
    S.getTextureFileName = function (i) { return (this._refs.Textures || [])[i] || ''; };
    S.getPhysicsFileName = function () { return this._refs.Physics || ''; };
    S.getPoseFileName = function () { return this._refs.Pose || ''; };
    S.getUserDataFile = function () { return this._refs.UserData || ''; };
    S.getExpressionCount = function () { return (this._refs.Expressions || []).length; };
    S.getExpressionName = function (i) { return this._refs.Expressions[i].Name; };
    S.getExpressionFileName = function (i) { return this._refs.Expressions[i].File; };
    S.getMotionGroupCount = function () { return this._groups.length; };
    S.getMotionGroupName = function (i) { return this._groups[i]; };
    S.getMotionCount = function (g) { return ((this._refs.Motions || {})[g] || []).length; };
    S.getMotionFileName = function (g, i) { return this._refs.Motions[g][i].File; };
    S.getMotionSoundFileName = function (g, i) { return this._refs.Motions[g][i].Sound || ''; };
    S.getMotionFadeInTimeValue = function (g, i) { var v = this._refs.Motions[g][i].FadeInTime; return v === undefined ? -1 : v; };
    S.getMotionFadeOutTimeValue = function (g, i) { var v = this._refs.Motions[g][i].FadeOutTime; return v === undefined ? -1 : v; };
    S.getEyeBlinkParameterCount = function () { return group(this._json, 'EyeBlink').length; };
    S.getEyeBlinkParameterId = function (i) { return group(this._json, 'EyeBlink')[i]; };
    S.getLipSyncParameterCount = function () { return group(this._json, 'LipSync').length; };
    S.getLipSyncParameterId = function (i) { return group(this._json, 'LipSync')[i]; };
    S.getHitAreasCount = function () { return (this._json.HitAreas || []).length; };
    S.getHitAreaId = function (i) { return this._json.HitAreas[i].Id; };
    S.getHitAreaName = function (i) { return this._json.HitAreas[i].Name; };
    S.getLayoutMap = function (map) {
        var l = this._json.Layout;
        if (!l) return false;
        for (var k in l) map.setValue(k, l[k]);
        return true;
    };

    // ---- the model (CubismModel) ----------------------------------------------------
    function CubismModel(h) {
        this.h = h;
        this._info = json(l2d('info', h));
        this._canvas = json(l2d('canvas', h));
    }
    var M = CubismModel.prototype;
    M.getParameterCount = function () { return l2d('pcount', this.h); };
    M.getParameterIndex = function (id) { return l2d('pindex', this.h, idOf(id)); };
    M.getParameterId = function (i) { return this._info.parameters[i]; };
    M.getParameterValueByIndex = function (i) { return l2d('pget', this.h, i); };
    M.setParameterValueByIndex = function (i, v, w) { l2d('pset', this.h, i, v, w === undefined ? 1 : w); };
    M.getParameterValueById = function (id) { return l2d('pgetid', this.h, idOf(id)); };
    M.setParameterValueById = function (id, v, w) { l2d('psetid', this.h, idOf(id), v, w === undefined ? 1 : w); };
    M.addParameterValueById = function (id, v, w) { l2d('paddid', this.h, idOf(id), v, w === undefined ? 1 : w); };
    M.multiplyParameterValueById = function (id, v, w) { l2d('pmulid', this.h, idOf(id), v, w === undefined ? 1 : w); };
    M.addParameterValueByIndex = function (i, v, w) { this.addParameterValueById(this._info.parameters[i], v, w); };
    M.multiplyParameterValueByIndex = function (i, v, w) { this.multiplyParameterValueById(this._info.parameters[i], v, w); };
    M.saveParameters = function () { l2d('save', this.h); };
    M.loadParameters = function () { l2d('load', this.h); };
    M.update = function () { l2d('update', this.h); };
    M.getCanvasWidth = function () { return this._canvas[0]; };
    M.getCanvasHeight = function () { return this._canvas[1]; };
    M.getPixelsPerUnit = function () { return this._canvas[2]; };
    M.getPartCount = function () { return this._info.parts.length; };
    M.getPartId = function (i) { return this._info.parts[i]; };
    M.getPartIndex = function (id) { return l2d('partindex', this.h, idOf(id)); };
    M.getPartOpacityByIndex = function (i) { return l2d('partget', this.h, i); };
    M.setPartOpacityByIndex = function (i, v) { l2d('partset', this.h, i, v); };
    M.getPartOpacityById = function (id) { var i = this.getPartIndex(id); return i < 0 ? 0 : this.getPartOpacityByIndex(i); };
    M.setPartOpacityById = function (id, v) { var i = this.getPartIndex(id); if (i >= 0) this.setPartOpacityByIndex(i, v); };
    M.getDrawableCount = function () { return this._info.drawables.length; };
    M.getDrawableId = function (i) { return this._info.drawables[i]; };
    M.getDrawableIndex = function (id) { return this._info.drawables.indexOf(idOf(id)); };
    M.getDrawableVertexPositions = function (i) { return new Float32Array(json(l2d('positions', this.h, i))); };
    M.getDrawableVertices = M.getDrawableVertexPositions;
    M.getDrawableVertexCount = function (i) { return this.getDrawableVertexPositions(i).length / 2; };
    M.getModel = function () { return this; };

    // ---- motions -------------------------------------------------------------------------
    // A motion's settings live on this object and travel with each start.
    function ACubismMotion() {}
    ACubismMotion.delete = function (m) { if (m && m.h) { l2d('free', m.h); m.h = 0; } };
    function CubismMotion(h) { this.h = h; this._settings = {}; this._finished = null; }
    var MO = CubismMotion.prototype = Object.create(ACubismMotion.prototype);
    MO.setFadeInTime = function (v) { this._settings.fadeIn = v; };
    MO.setFadeOutTime = function (v) { this._settings.fadeOut = v; };
    MO.setWeight = function (v) { this._settings.weight = v; };
    MO.setOffsetTime = function (v) { this._settings.offset = v; };
    MO.setIsLoop = function (v) { this._settings.loop = !!v; };
    MO.isLoop = function () { return !!this._settings.loop; };
    MO.setIsLoopFadeIn = function (v) { this._settings.loopFadeIn = !!v; };
    MO.setEffectIds = function (eyeBlink, lipSync) {
        this._settings.eyeBlink = eyeBlink ? eyeBlink._v.map(idOf) : [];
        this._settings.lipSync = lipSync ? lipSync._v.map(idOf) : [];
    };
    // The queue reports no per-motion completion; ENGINE's handler only logs.
    MO.setFinishedMotionHandler = function (f) { this._finished = f; };
    function CubismMotionManager() { this.h = l2d('manager'); }
    var MM = CubismMotionManager.prototype;
    MM.startMotionPriority = function (m, autoDelete, priority) { if (!m) return -1; l2d('start', this.h, m.h, JSON.stringify(m._settings), priority | 0); return m.h; };
    MM.startMotion = function (m) { if (!m) return -1; l2d('start', this.h, m.h, JSON.stringify(m._settings), -1); return m.h; };
    MM.updateMotion = function (model, dt) { return l2d('mupdate', this.h, model.h, dt); };
    MM.isFinished = function () { return l2d('mfinished', this.h); };
    MM.reserveMotion = function (p) { return l2d('reserve', this.h, p); };
    MM.setReservePriority = function (p) { l2d('setreserve', this.h, p); };
    MM.getCurrentPriority = function () { return json(l2d('priority', this.h))[0]; };
    MM.getReservePriority = function () { return json(l2d('priority', this.h))[1]; };
    MM.stopAllMotions = function () { l2d('stopall', this.h); };

    // ---- effects ----------------------------------------------------------------------------
    function CubismEyeBlink(setting) {
        var ids = [];
        if (setting) for (var i = 0; i < setting.getEyeBlinkParameterCount(); i++) ids.push(idOf(setting.getEyeBlinkParameterId(i)));
        this.h = l2d('eyeblink', JSON.stringify(ids));
        this._blinkingIntervalSeconds = 4; this._closingSeconds = 0.1; this._closedSeconds = 0.05; this._openingSeconds = 0.15;
    }
    CubismEyeBlink.create = function (setting) { return new CubismEyeBlink(setting); };
    CubismEyeBlink.prototype.setBlinkingInterval = function (s) { this._blinkingIntervalSeconds = s; };
    CubismEyeBlink.prototype.setBlinkingSetting = function (closing, closed, opening) { this._closingSeconds = closing; this._closedSeconds = closed; this._openingSeconds = opening; };
    CubismEyeBlink.prototype.updateParameters = function (model, dt) {
        l2d('blinkUpdate', this.h, model.h, dt, JSON.stringify({ interval: this._blinkingIntervalSeconds, closing: this._closingSeconds, closed: this._closedSeconds, opening: this._openingSeconds }));
    };
    function BreathParameterData(id, offset, peak, cycle, weight) { this.parameterId = id; this.offset = offset; this.peak = peak; this.cycle = cycle; this.weight = weight; }
    function CubismBreath() { this.h = l2d('breath'); this._breathParameters = new csmVector(); }
    CubismBreath.create = function () { return new CubismBreath(); };
    CubismBreath.prototype.setParameters = function (v) { this._breathParameters = v; };
    CubismBreath.prototype.getParameters = function () { return this._breathParameters; };
    CubismBreath.prototype.updateParameters = function (model, dt) {
        l2d('breathUpdate', this.h, model.h, dt, JSON.stringify(this._breathParameters._v.map(function (p) { return [idOf(p.parameterId), p.offset, p.peak, p.cycle, p.weight]; })));
    };
    function CubismTargetPoint() { this.h = l2d('target'); this._tx = 0; this._ty = 0; this._x = 0; this._y = 0; }
    CubismTargetPoint.prototype.set = function (x, y) { this._tx = x; this._ty = y; };
    CubismTargetPoint.prototype.update = function (dt) { var f = json(l2d('targetUpdate', this.h, dt, this._tx, this._ty)); this._x = f[0]; this._y = f[1]; };
    CubismTargetPoint.prototype.getX = function () { return this._x; };
    CubismTargetPoint.prototype.getY = function () { return this._y; };
    function Effect(kind) { return function (h) { this.h = h; this.kind = kind; }; }
    var CubismPhysics = Effect('physics'), CubismPose = Effect('pose');
    CubismPhysics.prototype.evaluate = function (model, dt) { l2d('physicsEval', this.h, model.h, dt); };
    CubismPose.prototype.updateParameters = function (model, dt) { l2d('poseUpdate', this.h, model.h, dt); };

    // ---- matrices --------------------------------------------------------------------------------
    function CubismMatrix44() { this._tr = new Float32Array([1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1]); }
    CubismMatrix44.prototype.setMatrix = function (m) { for (var i = 0; i < 16; i++) this._tr[i] = m[i]; };
    CubismMatrix44.prototype.getArray = function () { return this._tr; };
    CubismMatrix44.prototype.loadIdentity = function () { this.setMatrix([1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1]); };
    function CubismModelMatrix() { CubismMatrix44.call(this); this._layout = null; }
    CubismModelMatrix.prototype = Object.create(CubismMatrix44.prototype);
    CubismModelMatrix.prototype.setupFromLayout = function (map) { this._layout = map; };

    // ---- the user model and its renderer ----------------------------------------------------------
    function CubismRenderer_WebGL(user) { this._user = user; this._textures = []; this._mvp = null; }
    var RW = CubismRenderer_WebGL.prototype;
    RW.startUp = function () {};
    RW.bindTexture = function (i, texture) { this._textures[i] = texture; };
    RW.setIsPremultipliedAlpha = function (v) { this._premultiplied = v; };
    RW.setMvpMatrix = function (m) { this._mvp = m.getArray ? m.getArray() : m; };
    RW.setRenderState = function (fbo, viewport) { this._fbo = fbo; this._viewport = viewport; };
    RW.drawModel = function () { Graphics._live2dDraw(this._user._model.h, this._textures, this._mvp, 4); };
    RW.release = function () {};
    function CubismUserModel() {
        this._model = null; this._renderer = null; this._modelMatrix = null;
        this._motionManager = new CubismMotionManager(); this._expressionManager = new CubismMotionManager();
        this._dragManager = new CubismTargetPoint(); this._dragX = 0; this._dragY = 0;
        this._eyeBlink = null; this._breath = null; this._pose = null; this._physics = null; this._userData = null;
        this._initialized = false; this._updating = false; this._opacity = 1; this._lipsync = true;
    }
    var U = CubismUserModel.prototype;
    U.loadModel = function (buffer) {
        this._model = new CubismModel(l2d('moc', buffer));
        this._model.saveParameters();
        this._modelMatrix = new CubismModelMatrix();
    };
    U.loadMotion = function (buffer, size, name, onFinished) { var m = new CubismMotion(l2d('motion', buffer)); m._finished = onFinished || null; return m; };
    U.loadExpression = function (buffer) { return new CubismMotion(l2d('expression', buffer)); };
    U.loadPhysics = function (buffer) { this._physics = new CubismPhysics(l2d('physics', buffer)); };
    U.loadPose = function (buffer) { this._pose = new CubismPose(l2d('pose', buffer)); };
    U.loadUserData = function (buffer) { this._userData = JSON.parse(text(buffer)); };
    U.getModel = function () { return this._model; };
    U.createRenderer = function () { this._renderer = new CubismRenderer_WebGL(this); };
    U.getRenderer = function () { return this._renderer; };
    U.deleteRenderer = function () { this._renderer = null; };
    U.setDragging = function (x, y) { this._dragManager.set(x, y); };
    U.isInitialized = function () { return this._initialized; };
    U.setInitialized = function (v) { this._initialized = v; };
    U.isUpdating = function () { return this._updating; };
    U.setUpdating = function (v) { this._updating = v; };
    U.release = function () {};

    global.live2dframework = {
        framework: { CubismFramework: CubismFramework, Option: function () {} },
        cubismdebug: { LogLevel_Verbose: 0, LogLevel_Debug: 1, LogLevel_Info: 2, LogLevel_Warning: 3, LogLevel_Error: 4, LogLevel_Off: 5 },
        cubismdefaultparameterid: defaultIds,
        cubismmodelsettingjson: { CubismModelSettingJson: CubismModelSettingJson },
        cubismusermodel: { CubismUserModel: CubismUserModel },
        cubismmodel: { CubismModel: CubismModel },
        csmvector: { csmVector: csmVector },
        csmmap: { csmMap: csmMap },
        cubismbreath: { BreathParameterData: BreathParameterData, CubismBreath: CubismBreath },
        cubismeyeblink: { CubismEyeBlink: CubismEyeBlink },
        acubismmotion: { ACubismMotion: ACubismMotion },
        cubismmotion: { CubismMotion: CubismMotion },
        cubismmotionmanager: { CubismMotionManager: CubismMotionManager },
        cubismtargetpoint: { CubismTargetPoint: CubismTargetPoint },
        cubismmatrix44: { CubismMatrix44: CubismMatrix44 },
        cubismmodelmatrix: { CubismModelMatrix: CubismModelMatrix }
    };
    global.Live2DCubismCore = { Version: { csmGetVersion: function () { return 0x04000000; } } };

    // ---- Cubism 2.1 --------------------------------------------------------------------------------
    // The core's classes (Live2DModelWebGL, Live2DMotion, MotionQueueManager,
    // AMotion) and the sample framework's (L2DExpressionMotion, L2DEyeBlink,
    // L2DPose, L2DPhysics) on the page clock (`UtSystem.getUserTimeMSec`,
    // `Date.now()`); ENGINE subclasses MotionQueueManager.
    function now() { return Date.now(); }
    var UtSystem = { getUserTimeMSec: now, getSystemTimeMSec: now, getTimeMSec: now, setUserTimeMSec: function () {} };
    global.UtSystem = UtSystem;
    global.Live2D = { init: function () {}, setGL: function () {}, getGL: function () { return null; }, dispose: function () {} };
    var platform = null;
    global.Live2DFramework = { setPlatformManager: function (pm) { platform = pm; }, getPlatformManager: function () { return platform; } };
    function key(k) { return typeof k === 'number' ? k : idOf(k); }
    function Model21(h) {
        this.h = h;
        var c = json(l2d('p2canvas', h));
        this._w = c[0]; this._h = c[1]; this._textures = []; this._matrix = null;
        var self = this;
        // `_$5S._$_2`: the context's parameter array (ENGINE copies it to
        // save and restore parameters by index).
        this._$5S = {};
        Object.defineProperty(this._$5S, '_$_2', { get: function () { return new Float32Array(json(l2d('p2params', self.h))); } });
    }
    var M2 = Model21.prototype;
    M2.setParamFloat = function (k, v, w) { l2d('p2set', this.h, key(k), v, w === undefined ? 1 : w); };
    M2.addToParamFloat = function (k, v, w) { l2d('p2add', this.h, key(k), v, w === undefined ? 1 : w); };
    M2.multParamFloat = function (k, v, w) { l2d('p2mul', this.h, key(k), v, w === undefined ? 1 : w); };
    M2.getParamFloat = function (k) { return l2d('p2get', this.h, key(k)); };
    M2.getParamIndex = function (k) { return l2d('p2index', this.h, key(k)); };
    M2.setPartsOpacity = function (k, v) { l2d('part2set', this.h, key(k), v); };
    M2.getPartsOpacity = function (k) { return l2d('part2get', this.h, key(k)); };
    M2.getPartsDataIndex = function (k) { return l2d('part2index', this.h, key(k)); };
    M2.loadParam = function () { l2d('p2load', this.h); };
    M2.saveParam = function () { l2d('p2save', this.h); };
    M2.update = function () { l2d('p2update', this.h); };
    M2.getCanvasWidth = function () { return this._w; };
    M2.getCanvasHeight = function () { return this._h; };
    M2.setMatrix = function (m) { this._matrix = m; };
    M2.setTexture = function (i, t) { this._textures[i] = t; };
    M2.getModelContext = function () { return this._$5S; };
    M2.draw = function () { Graphics._live2dDraw(this.h, this._textures, this._matrix, 2); };
    M2.setPremultipliedAlpha = function () {};
    M2.isPremultipliedAlpha = function () { return true; };
    global.Live2DModelWebGL = { loadModel: function (buffer) { return new Model21(l2d('moc2', buffer)); } };
    // Motions and expressions keep their settings in CrySirror, read by
    // every queue that plays them.
    function AMotion() {}
    var AM = AMotion.prototype;
    AM.setFadeIn = function (v) { this._fadeIn = v; l2d('m2set', this.h, 'fadeIn', v); };
    AM.setFadeOut = function (v) { this._fadeOut = v; l2d('m2set', this.h, 'fadeOut', v); };
    AM.getFadeOut = function () { return this._fadeOut; };
    AM._$pT = function (v) { l2d('m2set', this.h, 'weight', v); };
    AM.setLoopFadeIn = function (v) { this._loopFadeIn = !!v; l2d('m2set', this.h, 'loopFadeIn', !!v); };
    AM.isLoopFadeIn = function () { return this._loopFadeIn; };
    Object.defineProperty(AM, '_$E', { get: function () { return !!this._loop; }, set: function (v) { this._loop = !!v; l2d('m2set', this.h, 'loop', !!v); } });
    function Motion21(h) { this.h = h; this._fadeIn = 1000; this._fadeOut = 1000; this._loop = false; this._loopFadeIn = true; }
    Motion21.prototype = Object.create(AM);
    global.AMotion = AMotion;
    global.Live2DMotion = { loadMotion: function (buffer) { return new Motion21(l2d('mtn', buffer)); } };
    function L2DExpressionMotion(h) { Motion21.call(this, h); }
    L2DExpressionMotion.prototype = Object.create(Motion21.prototype);
    L2DExpressionMotion.loadJson = function (buffer) {
        var e = new L2DExpressionMotion(l2d('exp2', buffer));
        var j = JSON.parse(text(buffer));
        e._fadeIn = parseInt(j.fade_in) > 0 ? parseInt(j.fade_in) : 1000;
        e._fadeOut = parseInt(j.fade_out) > 0 ? parseInt(j.fade_out) : 1000;
        return e;
    };
    global.L2DExpressionMotion = L2DExpressionMotion;
    function MotionQueueManager() { this.h = l2d('q2'); }
    MotionQueueManager.prototype = {
        constructor: MotionQueueManager,
        startMotion: function (m) { if (!m) return -1; l2d('q2start', this.h, m.h, now()); return m.h; },
        updateParam: function (model) { return l2d('q2update', this.h, model.h, now()); },
        isFinished: function () { return l2d('q2finished', this.h); },
        stopAllMotions: function () { l2d('q2stop', this.h); }
    };
    global.MotionQueueManager = MotionQueueManager;
    function L2DEyeBlink() {
        this.h = l2d('blink2');
        this.blinkIntervalMsec = 4000; this.closingMotionMsec = 100; this.closedMotionMsec = 50; this.openingMotionMsec = 150;
        this.closeIfZero = true; this.eyeID_L = 'PARAM_EYE_L_OPEN'; this.eyeID_R = 'PARAM_EYE_R_OPEN';
    }
    L2DEyeBlink.prototype.setInterval = function (v) { this.blinkIntervalMsec = v; };
    L2DEyeBlink.prototype.setEyeMotion = function (closing, closed, opening) { this.closingMotionMsec = closing; this.closedMotionMsec = closed; this.openingMotionMsec = opening; };
    L2DEyeBlink.prototype.updateParam = function (model) {
        l2d('blink2update', this.h, model.h, now(), JSON.stringify({ interval: this.blinkIntervalMsec, closing: this.closingMotionMsec, closed: this.closedMotionMsec, opening: this.openingMotionMsec }));
    };
    global.L2DEyeBlink = L2DEyeBlink;
    function L2DPose(h) { this.h = h; this.lastModel = null; this.lastTime = 0; this.partsGroups = []; }
    L2DPose.load = function (buffer) { return new L2DPose(l2d('pose2', buffer)); };
    L2DPose.prototype.initParam = function (model) {
        this.partsGroups = json(l2d('pose2init', this.h, model.h)).map(function (g) {
            return g.map(function (p) { return { paramIndex: p[0], partsIndex: p[1], id: p[2] }; });
        });
    };
    L2DPose.prototype.updateParam = function (model) {
        if (model == null) return;
        if (model !== this.lastModel) this.initParam(model);
        this.lastModel = model;
        l2d('pose2update', this.h, model.h, now());
    };
    global.L2DPose = L2DPose;
    function L2DPhysics(h) { this.h = h; }
    L2DPhysics.load = function (buffer) { return new L2DPhysics(l2d('phys2', buffer, now())); };
    L2DPhysics.prototype.updateParam = function (model) { l2d('phys2update', this.h, model.h, now()); };
    global.L2DPhysics = L2DPhysics;
})(this);
