// SPDX-License-Identifier: MPL-2.0
//! CPU evaluation of a material's generic code as its vertex stage runs it
//! (`GLSL::ShaderGenerator` vertex form: textures read with
//! `texture2DLod(name, GetUV(uv), 0.0)`), for `worldPositionOffset`. The
//! generated code is straight-line GLSL: typed declarations and
//! assignments over float vectors, swizzles, arithmetic with scalar
//! broadcasting, comparisons, `?:` and the builtins below. Anything else is
//! an error, so callers fall back visibly.
use crate::material::MaterialFile;
use anyhow::{Context, Result, bail, ensure};
use glam::{Vec2, Vec3};
use std::collections::HashMap;

/// A float scalar or vector of up to four components.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Value {
    v: [f32; 4],
    n: usize,
}
impl Value {
    pub fn new(v: &[f32]) -> Self {
        let mut a = [0.; 4];
        a[..v.len()].copy_from_slice(v);
        Value { v: a, n: v.len() }
    }
    fn scalar(x: f32) -> Self {
        Value::new(&[x])
    }
    pub fn vec3(&self) -> Vec3 {
        Vec3::new(self.v[0], self.get(1), self.get(2))
    }
    fn get(&self, i: usize) -> f32 {
        if self.n == 1 { self.v[0] } else { self.v[i] }
    }
    fn map(self, f: impl Fn(f32) -> f32) -> Value {
        let mut out = self;
        for i in 0..self.n {
            out.v[i] = f(self.v[i]);
        }
        out
    }
    fn zip(a: Value, b: Value, f: impl Fn(f32, f32) -> f32) -> Result<Value> {
        let n = a.n.max(b.n);
        ensure!(a.n == b.n || a.n == 1 || b.n == 1, "component counts {} and {}", a.n, b.n);
        Ok(Value::new(&(0..n).map(|i| f(a.get(i), b.get(i))).collect::<Vec<_>>()))
    }
    fn zip3(a: Value, b: Value, c: Value, f: impl Fn(f32, f32, f32) -> f32) -> Result<Value> {
        let n = a.n.max(b.n).max(c.n);
        ensure!([a.n, b.n, c.n].iter().all(|&k| k == n || k == 1), "component counts");
        Ok(Value::new(&(0..n).map(|i| f(a.get(i), b.get(i), c.get(i))).collect::<Vec<_>>()))
    }
    fn dot(a: Value, b: Value) -> f32 {
        (0..a.n.max(b.n)).map(|i| a.get(i) * b.get(i)).sum()
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Num(f32),
    Id(String),
    P(&'static str),
}

fn lex(src: &str) -> Result<Vec<Tok>> {
    const PUNCT: [&str; 22] = ["<=", ">=", "==", "!=", "&&", "||", "+", "-", "*", "/", "(", ")", ",", ";", ".", "=", "<", ">", "?", ":", "!", "%"];
    let b = src.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c.is_ascii_whitespace() {
            i += 1;
        } else if c == b'/' && b.get(i + 1) == Some(&b'/') {
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
        } else if c.is_ascii_digit() || (c == b'.' && b.get(i + 1).is_some_and(u8::is_ascii_digit)) {
            let s = i;
            while i < b.len() && (b[i].is_ascii_digit() || b[i] == b'.' || b[i] == b'e' || b[i] == b'E' || ((b[i] == b'-' || b[i] == b'+') && matches!(b[i - 1], b'e' | b'E'))) {
                i += 1;
            }
            let text = src[s..i].trim_end_matches(['f', 'F']);
            out.push(Tok::Num(text.parse().with_context(|| format!("number {text}"))?));
            if i < b.len() && (b[i] == b'f' || b[i] == b'F') {
                i += 1;
            }
        } else if c.is_ascii_alphabetic() || c == b'_' {
            let s = i;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            out.push(Tok::Id(src[s..i].to_owned()));
        } else {
            let p = PUNCT.iter().find(|p| src[i..].starts_with(**p)).with_context(|| format!("character {:?}", c as char))?;
            out.push(Tok::P(p));
            i += p.len();
        }
    }
    Ok(out)
}

const TYPES: [(&str, usize); 4] = [("float", 1), ("vec2", 2), ("vec3", 3), ("vec4", 4)];

/// Samples a material texture (its index in [`MaterialFile::textures`]) at
/// a UV, returning straight RGBA in 0..1 as the GL sampler does.
pub type Sampler<'a> = dyn Fn(usize, Vec2) -> [f32; 4] + 'a;

struct Eval<'a> {
    toks: Vec<Tok>,
    at: usize,
    vars: HashMap<String, Value>,
    textures: HashMap<String, usize>,
    sample: &'a Sampler<'a>,
}

impl Eval<'_> {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.at)
    }
    fn eat(&mut self, p: &str) -> bool {
        if matches!(self.peek(), Some(Tok::P(q)) if *q == p) {
            self.at += 1;
            true
        } else {
            false
        }
    }
    fn expect(&mut self, p: &str) -> Result<()> {
        ensure!(self.eat(p), "expected {p:?} at token {}", self.at);
        Ok(())
    }
    fn ident(&mut self) -> Result<String> {
        match self.toks.get(self.at) {
            Some(Tok::Id(s)) => {
                self.at += 1;
                Ok(s.clone())
            }
            t => bail!("expected a name, found {t:?}"),
        }
    }
    fn statements(&mut self) -> Result<()> {
        while self.at < self.toks.len() {
            let name = self.ident()?;
            let (name, width) = match TYPES.iter().find(|(t, _)| *t == name) {
                Some(&(_, w)) => (self.ident()?, Some(w)),
                None => (name, None),
            };
            self.expect("=")?;
            let mut v = self.expr()?;
            self.expect(";")?;
            if let Some(w) = width {
                v = construct(w, &[v])?;
            }
            self.vars.insert(name, v);
        }
        Ok(())
    }
    fn expr(&mut self) -> Result<Value> {
        let c = self.binary(0)?;
        if self.eat("?") {
            let a = self.expr()?;
            self.expect(":")?;
            let b = self.expr()?;
            return Ok(if c.v[0] != 0. { a } else { b });
        }
        Ok(c)
    }
    fn binary(&mut self, min: u8) -> Result<Value> {
        let mut a = self.unary()?;
        loop {
            let (op, prec) = match self.peek() {
                Some(Tok::P(p)) => match *p {
                    "||" => (*p, 1),
                    "&&" => (*p, 2),
                    "==" | "!=" => (*p, 3),
                    "<" | ">" | "<=" | ">=" => (*p, 4),
                    "+" | "-" => (*p, 5),
                    "*" | "/" => (*p, 6),
                    _ => break,
                },
                _ => break,
            };
            if prec <= min {
                break;
            }
            self.at += 1;
            let b = self.binary(prec)?;
            let bool_ = |x: bool| Value::scalar(if x { 1. } else { 0. });
            a = match op {
                "+" => Value::zip(a, b, |x, y| x + y)?,
                "-" => Value::zip(a, b, |x, y| x - y)?,
                "*" => Value::zip(a, b, |x, y| x * y)?,
                "/" => Value::zip(a, b, |x, y| x / y)?,
                "<" => bool_(a.v[0] < b.v[0]),
                ">" => bool_(a.v[0] > b.v[0]),
                "<=" => bool_(a.v[0] <= b.v[0]),
                ">=" => bool_(a.v[0] >= b.v[0]),
                "==" => bool_(a == b),
                "!=" => bool_(a != b),
                "&&" => bool_(a.v[0] != 0. && b.v[0] != 0.),
                _ => bool_(a.v[0] != 0. || b.v[0] != 0.),
            };
        }
        Ok(a)
    }
    fn unary(&mut self) -> Result<Value> {
        if self.eat("-") {
            return Ok(self.unary()?.map(|x| -x));
        }
        if self.eat("+") {
            return self.unary();
        }
        if self.eat("!") {
            let v = self.unary()?;
            return Ok(Value::scalar(if v.v[0] == 0. { 1. } else { 0. }));
        }
        let mut v = self.primary()?;
        while self.eat(".") {
            let s = self.ident()?;
            ensure!((1..=4).contains(&s.len()), "swizzle {s}");
            let idx = s
                .chars()
                .map(|c| match c {
                    'x' | 'r' | 's' => Ok(0),
                    'y' | 'g' | 't' => Ok(1),
                    'z' | 'b' | 'p' => Ok(2),
                    'w' | 'a' | 'q' => Ok(3),
                    _ => bail!("swizzle {s}"),
                })
                .collect::<Result<Vec<usize>>>()?;
            ensure!(idx.iter().all(|&i| i < v.n || v.n == 1), "swizzle {s} of a {}-vector", v.n);
            v = Value::new(&idx.iter().map(|&i| v.get(i)).collect::<Vec<_>>());
        }
        Ok(v)
    }
    fn args(&mut self) -> Result<Vec<Value>> {
        let mut out = Vec::new();
        if self.eat(")") {
            return Ok(out);
        }
        loop {
            out.push(self.expr()?);
            if self.eat(")") {
                return Ok(out);
            }
            self.expect(",")?;
        }
    }
    fn primary(&mut self) -> Result<Value> {
        match self.toks.get(self.at).cloned() {
            Some(Tok::Num(x)) => {
                self.at += 1;
                Ok(Value::scalar(x))
            }
            Some(Tok::P("(")) => {
                self.at += 1;
                let v = self.expr()?;
                self.expect(")")?;
                Ok(v)
            }
            Some(Tok::Id(name)) => {
                self.at += 1;
                if !self.eat("(") {
                    return self.vars.get(&name).copied().with_context(|| format!("unknown name {name}"));
                }
                // A texture read: the sampler name is not a value.
                if name == "texture2DLod" || name == "texture2D" {
                    let tex = self.ident()?;
                    self.expect(",")?;
                    let rest = self.args()?;
                    let slot = *self.textures.get(&tex).with_context(|| format!("unknown texture {tex}"))?;
                    let uv = rest.first().context("texture coordinate")?;
                    return Ok(Value::new(&(self.sample)(slot, Vec2::new(uv.v[0], uv.get(1)))));
                }
                let a = self.args()?;
                call(&name, &a)
            }
            t => bail!("unexpected {t:?}"),
        }
    }
}

fn construct(width: usize, args: &[Value]) -> Result<Value> {
    if args.len() == 1 && args[0].n == 1 {
        return Ok(Value::new(&vec![args[0].v[0]; width]));
    }
    let flat: Vec<f32> = args.iter().flat_map(|a| a.v[..a.n].to_vec()).collect();
    ensure!(flat.len() >= width, "constructor with {} components for {width}", flat.len());
    Ok(Value::new(&flat[..width]))
}

fn call(name: &str, a: &[Value]) -> Result<Value> {
    if let Some(&(_, w)) = TYPES.iter().find(|(t, _)| *t == name) {
        return construct(w, a);
    }
    let arg = |i: usize| a.get(i).copied().with_context(|| format!("{name} argument {i}"));
    let x = arg(0)?;
    Ok(match (name, a.len()) {
        ("GetUV", 1) => x, // mUVInversed (0, 1): unchanged.
        ("sin", 1) => x.map(f32::sin),
        ("cos", 1) => x.map(f32::cos),
        ("tan", 1) => x.map(f32::tan),
        ("asin", 1) => x.map(f32::asin),
        ("acos", 1) => x.map(f32::acos),
        ("atan", 1) => x.map(f32::atan),
        ("atan", 2) => Value::zip(x, arg(1)?, f32::atan2)?,
        // The generated `atan2(y, x)` helper.
        ("atan2", 2) => Value::zip(x, arg(1)?, |y, x| if x == 0. { y.signum() * 3.141592 / 2. } else { y.atan2(x) })?,
        ("pow", 2) => Value::zip(x, arg(1)?, f32::powf)?,
        ("exp", 1) => x.map(f32::exp),
        ("log", 1) => x.map(f32::ln),
        ("exp2", 1) => x.map(f32::exp2),
        ("log2", 1) => x.map(f32::log2),
        ("sqrt", 1) => x.map(f32::sqrt),
        ("inversesqrt", 1) => x.map(|v| 1. / v.sqrt()),
        ("abs", 1) => x.map(f32::abs),
        ("sign", 1) => x.map(|v| if v > 0. { 1. } else if v < 0. { -1. } else { 0. }),
        ("floor", 1) => x.map(f32::floor),
        ("ceil", 1) => x.map(f32::ceil),
        ("fract" | "FRAC", 1) => x.map(|v| v - v.floor()),
        ("mod" | "MOD", 2) => Value::zip(x, arg(1)?, |a, b| a - b * (a / b).floor())?,
        ("min", 2) => Value::zip(x, arg(1)?, f32::min)?,
        ("max", 2) => Value::zip(x, arg(1)?, f32::max)?,
        ("clamp", 3) => Value::zip3(x, arg(1)?, arg(2)?, |v, lo, hi| v.max(lo).min(hi))?,
        ("saturate", 1) => x.map(|v| v.clamp(0., 1.)),
        ("mix" | "LERP", 3) => Value::zip3(x, arg(1)?, arg(2)?, |a, b, t| a + (b - a) * t)?,
        ("step", 2) => Value::zip(x, arg(1)?, |e, v| if v < e { 0. } else { 1. })?,
        ("smoothstep", 3) => Value::zip3(x, arg(1)?, arg(2)?, |e0, e1, v| {
            let t = ((v - e0) / (e1 - e0)).clamp(0., 1.);
            t * t * (3. - 2. * t)
        })?,
        ("length", 1) => Value::scalar(Value::dot(x, x).sqrt()),
        ("distance", 2) => {
            let d = Value::zip(x, arg(1)?, |a, b| a - b)?;
            Value::scalar(Value::dot(d, d).sqrt())
        }
        ("dot", 2) => Value::scalar(Value::dot(x, arg(1)?)),
        ("normalize", 1) => {
            let l = Value::dot(x, x).sqrt();
            x.map(|v| v / l)
        }
        ("cross", 2) => {
            let c = x.vec3().cross(arg(1)?.vec3());
            Value::new(&c.to_array())
        }
        _ => bail!("function {name}/{}", a.len()),
    })
}

/// Inputs of one vertex of the material vertex stage.
pub struct VertexInputs {
    pub uv1: Vec2,
    pub uv2: Vec2,
    pub world_pos: Vec3,
    pub normal: Vec3,
    pub tangent: Vec3,
    pub binormal: Vec3,
    pub color: [f32; 4],
    pub object_scale: Vec3,
    pub custom: [[f32; 4]; 2],
    /// Model batches read the custom data as the vec4 uniforms.
    pub model: bool,
}

/// The vertex-stage generic code with its declared names, ready to run per
/// vertex.
pub struct VertexProgram {
    toks: Vec<Tok>,
    textures: HashMap<String, usize>,
    globals: HashMap<String, Value>,
    custom: [usize; 2],
}

impl VertexProgram {
    /// Prepares `m`'s code with the predefined uniforms (renderer time,
    /// camera position) and the node's uniform values.
    pub fn new(m: &MaterialFile, uniforms: &[[f32; 4]], time: f32, camera_position: Vec3) -> Result<Self> {
        let slots = m.textures.len().min(crate::shaders::MATERIAL_TEXTURE_SLOTS);
        let mut code = m
            .code
            .replace("$F1$", "float")
            .replace("$F2$", "vec2")
            .replace("$F3$", "vec3")
            .replace("$F4$", "vec4")
            .replace("$TIME$", "predefined_uniform.x")
            .replace("$UV$", "uv")
            .replace("$MOD", "mod");
        let mut textures = HashMap::new();
        for (i, t) in m.textures.iter().enumerate() {
            let (p, s) = (format!("$TEX_P{}$", t.index), format!("$TEX_S{}$", t.index));
            code = if i < slots {
                textures.insert(t.name.clone(), i);
                code.replace(&p, &format!("texture2DLod({},GetUV(", t.name)).replace(&s, "), 0.0)")
            } else {
                code.replace(&p, "vec4(").replace(&s, ",0.0,1.0)")
            };
        }
        ensure!(!code.contains('$'), "unreplaced generator key in the material code");
        let mut globals = HashMap::new();
        globals.insert("predefined_uniform".to_owned(), Value::new(&[time, 0.5, 0.5, 0.5]));
        globals.insert("cameraPosition".to_owned(), Value::new(&[camera_position.x, camera_position.y, camera_position.z, 1.]));
        globals.insert("mUVInversed".to_owned(), Value::new(&[0., 1., 0., 1.]));
        for (name, v) in m.uniforms.iter().zip(uniforms) {
            globals.insert(name.clone(), Value::new(v));
        }
        Ok(Self { toks: lex(&code)?, textures, globals, custom: [m.custom_count(0), m.custom_count(1)] })
    }
    /// `worldPositionOffset` of one vertex.
    pub fn offset(&self, v: &VertexInputs, sample: &Sampler) -> Result<Vec3> {
        let mut vars = self.globals.clone();
        let v3 = |x: Vec3| Value::new(&x.to_array());
        vars.insert("uv1".into(), Value::new(&v.uv1.to_array()));
        vars.insert("uv2".into(), Value::new(&v.uv2.to_array()));
        vars.insert("worldPos".into(), v3(v.world_pos));
        vars.insert("worldNormal".into(), v3(v.normal));
        vars.insert("worldTangent".into(), v3(v.tangent));
        vars.insert("worldBinormal".into(), v3(v.binormal));
        vars.insert("pixelNormalDir".into(), v3(v.normal));
        vars.insert("vcolor".into(), Value::new(&v.color));
        vars.insert("objectScale".into(), v3(v.object_scale));
        for k in 0..2 {
            let n = if v.model { 4 } else { self.custom[k] };
            if self.custom[k] > 0 {
                vars.insert(format!("customData{}", k + 1), Value::new(&v.custom[k][..n]));
            }
        }
        let mut e = Eval { toks: self.toks.clone(), at: 0, vars, textures: self.textures.clone(), sample };
        e.statements()?;
        let o = e.vars.get("worldPositionOffset").context("no worldPositionOffset")?;
        ensure!(o.n == 3, "worldPositionOffset with {} components", o.n);
        Ok(o.vec3())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn straight_line_code_with_textures_and_builtins() {
        let m = MaterialFile {
            lit: false,
            refraction: false,
            custom_data: [2, 0],
            textures: vec![crate::material::MaterialTexture { name: "efk_texture_1".into(), index: 0, repeat: true }],
            uniforms: vec!["efk_uniform_2".into()],
            code: "$F1$ val0=sin($TIME$);\n$F4$ val1 = $TEX_P0$$UV$1$TEX_S0$;\n$F3$ val2=(worldNormal*$F3$(val1.x,val1.x,val1.x));\n\
                   $F3$ worldPositionOffset = val2*customData1.y + efk_uniform_2.xyz * (uv1.x > 0.5 ? 1.0 : 0.0) + MOD(3.5, 2.0);\n"
                .into(),
        };
        let p = VertexProgram::new(&m, &[[1., 2., 3., 0.]], std::f32::consts::FRAC_PI_2, Vec3::ZERO).unwrap();
        let inputs = VertexInputs {
            uv1: Vec2::new(0.75, 0.),
            uv2: Vec2::ZERO,
            world_pos: Vec3::ZERO,
            normal: Vec3::Z,
            tangent: Vec3::X,
            binormal: Vec3::Y,
            color: [1.; 4],
            object_scale: Vec3::ONE,
            custom: [[0., 2., 0., 0.], [0.; 4]],
            model: false,
        };
        let sample = |slot: usize, uv: Vec2| [if slot == 0 { uv.x } else { 0. }, 0., 0., 1.];
        let o = p.offset(&inputs, &sample).unwrap();
        // worldNormal·0.75·2 + (1, 2, 3) + 1.5.
        assert_eq!(o, Vec3::new(2.5, 3.5, 6.));
        let mut bad = m.clone();
        bad.code = "$F3$ worldPositionOffset = SampleGradient(x);\n".into();
        assert!(VertexProgram::new(&bad, &[[0.; 4]], 0., Vec3::ZERO).unwrap().offset(&inputs, &sample).is_err());
    }
}
