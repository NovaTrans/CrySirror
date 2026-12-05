//! UTF-16 DateTime / DateTimeOffset parsing. The host CLR is used only by the
//! independently generated fixtures, never by this implementation.
//!
//! Exact parsing shares the public format vocabulary with the formatter. The
//! general parser accepts a bounded set of culture, numeric and named-date
//! grammars; each attempt is charged to the execution budget. Managed provider
//! and Calendar calls retain their actual exception and GC lifetime semantics.
use super::*;
#[cfg(test)]
mod tests;

const LEADING: i32 = 1;
const TRAILING: i32 = 2;
const INNER: i32 = 4;
const NO_CURRENT: i32 = 8;
const ADJUST: i32 = 16;
const LOCAL: i32 = 32;
const UNIVERSAL: i32 = 64;
const ROUNDTRIP: i32 = 128;

#[derive(Clone, Copy, Debug, Default)]
struct Parts {
    year: Option<i32>, month: Option<i32>, day: Option<i32>,
    hour: Option<i32>, minute: Option<i32>, second: Option<i32>,
    fraction: Option<i64>, weekday: Option<i32>, era: Option<i32>,
    pm: Option<bool>, twelve_hour: bool, two_digit_year: bool,
    offset: Option<i32>, utc_mark: bool,
}

type Parsed<T> = std::result::Result<T, ()>;
fn units(s: &str) -> Vec<u16> { s.encode_utf16().collect() }
fn digit(c: u16) -> bool { (48..=57).contains(&c) }
fn white(c: u16) -> bool {
    matches!(c, 9..=13 | 32 | 0x85 | 0xa0 | 0x1680 | 0x2000..=0x200a | 0x2028 | 0x2029 | 0x202f | 0x205f | 0x3000)
}
fn trim(mut s: &[u16], left: bool, right: bool) -> &[u16] {
    if left { while s.first().is_some_and(|c| white(*c)) { s = &s[1..]; } }
    if right { while s.last().is_some_and(|c| white(*c)) { s = &s[..s.len()-1]; } }
    s
}
fn assign<T: Copy + Eq>(slot: &mut Option<T>, value: T) -> Parsed<()> {
    if slot.is_some_and(|old| old != value) { return Err(()); }
    *slot = Some(value); Ok(())
}
fn case_equal(a: u16, b: u16) -> bool {
    if a == b { return true; }
    match (char::from_u32(u32::from(a)), char::from_u32(u32::from(b))) {
        (Some(a), Some(b)) => a.to_lowercase().eq(b.to_lowercase()),
        _ => false,
    }
}
fn starts_name(text: &[u16], name: &[u16]) -> bool {
    !name.is_empty() && text.len() >= name.len()
        && text.iter().zip(name).all(|(&a,&b)| case_equal(a,b) || white(a) && white(b))
}

struct Cursor<'a> { text: &'a [u16], at: usize, inner: bool, relaxed: bool, fraction_marker: bool }
impl<'a> Cursor<'a> {
    fn whitespace(&mut self) { while self.text.get(self.at).is_some_and(|c| white(*c)) { self.at += 1; } }
    fn number(&mut self, minimum: usize, maximum: usize) -> Parsed<(i32,usize)> {
        let start = self.at; let mut value = 0i32;
        while self.at < self.text.len() && self.at-start < maximum && digit(self.text[self.at]) {
            value = value.checked_mul(10).and_then(|n| n.checked_add(i32::from(self.text[self.at]-48))).ok_or(())?;
            self.at += 1;
        }
        if self.at-start < minimum { return Err(()); }
        Ok((value,self.at-start))
    }
    fn literal(&mut self, literal: &[u16]) -> Parsed<()> {
        for &unit in literal {
            if white(unit) && self.inner {
                if self.relaxed&&self.at>0&&digit(self.text[self.at-1])
                    &&self.text.get(self.at).is_some_and(|c|digit(*c)){return Err(());}
                self.whitespace();
            } else {
                if self.text.get(self.at) != Some(&unit) { return Err(()); }
                self.at += 1;
            }
        }
        Ok(())
    }
    fn name(&mut self, lists: &[&[Vec<u16>]]) -> Parsed<usize> {
        let mut best = None;
        for names in lists { for (index,name) in names.iter().enumerate() {
            if starts_name(&self.text[self.at..],name) && best.is_none_or(|(_,n)| name.len()>n) {
                best=Some((index,name.len()));
            }
        }}
        let (index,length)=best.ok_or(())?; self.at+=length; Ok(index)
    }
    fn invariant_name(&mut self,names:&[&str])->Parsed<usize>{
        let mut best=None;
        for (index,name) in names.iter().enumerate(){
            if self.text.len()-self.at>=name.len()
                &&self.text[self.at..].iter().zip(name.bytes()).all(|(&unit,b)|case_equal(unit,u16::from(b)))
                &&best.is_none_or(|(_,length)|name.len()>length){best=Some((index,name.len()));}
        }
        let(index,length)=best.ok_or(())?;self.at+=length;Ok(index)
    }
    fn zone(&mut self, width: usize) -> Parsed<i32> {
        let negative = match self.text.get(self.at) { Some(45)=>true,Some(43)=>false,_=>return Err(()) };
        self.at += 1;
        let (hours,minutes) = if self.relaxed {
            let(value,count)=self.number(1,4)?;
            if count>=3{(value/100,value%100)}else if self.text.get(self.at)==Some(&58){self.at+=1;(value,self.number(1,2)?.0)}else{(value,0)}
        }else{
            let(hours,_)=self.number(if width==2{2}else{1},2)?;
            let minutes=if width>=3{if self.text.get(self.at)==Some(&58){self.at+=1;}self.number(2,2)?.0}else{0};(hours,minutes)
        };
        if hours>14 || minutes>59 || hours==14 && minutes!=0 {return Err(());}
        Ok((hours*60+minutes)*if negative{-1}else{1})
    }
}

fn custom(text: &[u16], pattern: &[u16], data: &format::DateFormat, style: i32, relaxed: bool) -> Parsed<Parts> {
    let text=trim(text,style&LEADING!=0,style&TRAILING!=0);
    // Trailing-white and inner-white styles also permit whitespace literals
    // at the beginning of an exact pattern to be absent (CoreCLR contract).
    let pattern=trim(pattern,style&(LEADING|TRAILING|INNER)!=0,style&(TRAILING|INNER)!=0);
    if text.is_empty() || pattern.is_empty() {return Err(());}
    let mut c=Cursor{text,at:0,inner:style&INNER!=0,relaxed,fraction_marker:false};
    let mut parts=Parts::default();let mut f=0;
    while f<pattern.len() {
        let mut unit=pattern[f];
        if c.inner {c.whitespace();}
        if unit==39 || unit==34 {
            let quote=unit;f+=1;let mut closed=false;
            while f<pattern.len(){
                if pattern[f]==quote {f+=1;closed=true;break;}
                if pattern[f]==92 {f+=1;if f==pattern.len(){return Err(());}}
                c.literal(&pattern[f..f+1])?;f+=1;
            }
            if !closed{return Err(());}continue;
        }
        if unit==92 {
            f+=1;if f==pattern.len(){return Err(());}c.literal(&pattern[f..f+1])?;f+=1;continue;
        }
        let single=unit==37;
        if single {f+=1;if f==pattern.len()||pattern[f]==37{return Err(());}unit=pattern[f];}
        let mut width=1; if !single {while pattern.get(f+width)==Some(&unit){width+=1;}}
        f+=width;
        let numeric=|c:&mut Cursor<'_>,max:usize| c.number(if c.relaxed||width==1{1}else{width},if c.relaxed{max}else if width==1{max}else{width});
        match unit {
            121 => {
                let (value,count)=if relaxed {c.number(1,4)?}else if width<=2{c.number(if width==1{1}else{2},2)?}else{c.number(width,width)?};
                assign(&mut parts.year,value)?;
                parts.two_digit_year |= if relaxed {count<=2}else{width<=2};
            }
            77 if width<=2 => {let(n,_)=numeric(&mut c,2)?;assign(&mut parts.month,n)?;}
            77 => {
                let local=if width==3 {c.name(&[&data.abbreviated_months,&data.abbreviated_genitive_months])}
                    else{c.name(&[&data.months,&data.genitive_months])};
                let n=match local{Ok(value)=>value,Err(_)if relaxed=>c.invariant_name(if width==3{
                    &["Jan","Feb","Mar","Apr","May","Jun","Jul","Aug","Sep","Oct","Nov","Dec"]
                }else{&["January","February","March","April","May","June","July","August","September","October","November","December"]})?,Err(_)=>return Err(())};
                assign(&mut parts.month,n as i32+1)?;
            }
            100 if width<=2 => {let(n,_)=numeric(&mut c,2)?;assign(&mut parts.day,n)?;}
            100 => {
                let local=c.name(&[if width==3{&data.abbreviated_days}else{&data.days}]);
                let n=match local{Ok(value)=>value,Err(_)if relaxed=>c.invariant_name(if width==3{&["Sun","Mon","Tue","Wed","Thu","Fri","Sat"]}
                    else{&["Sunday","Monday","Tuesday","Wednesday","Thursday","Friday","Saturday"]})?,Err(_)=>return Err(())};
                assign(&mut parts.weekday,n as i32)?;
            }
            72 | 104 => {
                let(n,_)=numeric(&mut c,2)?; if n>if unit==104{12}else{23}{return Err(());}
                assign(&mut parts.hour,n)?;parts.twelve_hour|=unit==104;
            }
            109 => {let(n,_)=numeric(&mut c,2)?;if n>59{return Err(());}assign(&mut parts.minute,n)?;}
            115 => {let(n,_)=numeric(&mut c,2)?;if n>59{return Err(());}assign(&mut parts.second,n)?;}
            102 | 70 => {
                if width>7{return Err(());}
                if relaxed {
                    let start=c.at;let mut value=0.0f64;let mut place=0.1f64;
                    // The permissive parser's independently observed binary64
                    // accumulation/rounding differs from truncating at 7 digits.
                    // Continue scanning after place underflows without growth.
                    while text.get(c.at).is_some_and(|unit|digit(*unit)) {
                        value+=f64::from(text[c.at]-48)*place;place*=0.1;c.at+=1;
                    }
                    if c.at>start&&!c.fraction_marker{return Err(());}
                    assign(&mut parts.fraction,(value*SECOND as f64).round_ties_even()as i64)?;
                }else{
                    let(n,count)=c.number(if unit==70{0}else{width},width)?;
                    assign(&mut parts.fraction,i64::from(n)*10i64.pow((7-count)as u32))?;
                }
            }
            116 => {
                let am=if width==1{&data.am[..data.am.len().min(1)]}else{&data.am};
                let pm=if width==1{&data.pm[..data.pm.len().min(1)]}else{&data.pm};
                let am_match=starts_name(&text[c.at..],am);let pm_match=starts_name(&text[c.at..],pm);
                let (is_pm,length)=if pm_match&&(!am_match||pm.len()>am.len()){(true,pm.len())}
                    else if am_match{(false,am.len())}else if am.is_empty(){(false,0)}else{return Err(());};
                c.at+=length;assign(&mut parts.pm,is_pm)?;
            }
            122 => {let n=c.zone(width)?;assign(&mut parts.offset,n)?;}
            75 => {
                // K is a single optional token even if repeated. Z and numeric
                // zero are intentionally distinguishable for RoundtripKind.
                for _ in 0..width {
                    match text.get(c.at){
                        Some(90)=>{c.at+=1;assign(&mut parts.offset,0)?;parts.utc_mark=true;},
                        Some(122)if relaxed=>{c.at+=1;assign(&mut parts.offset,0)?;parts.utc_mark=true;},
                        _ if relaxed&&starts_name(&text[c.at..],&[71,77,84])=>{c.at+=3;assign(&mut parts.offset,0)?;parts.utc_mark=true;},
                        Some(43|45)=>{let n=c.zone(3)?;assign(&mut parts.offset,n)?;},
                        _=>{},
                    }
                }
            }
            103 => {
                let names=[data.era.clone(),units("AD"),units("A.D.")];
                let mut best=0;
                for name in &names {if starts_name(&text[c.at..],name){best=best.max(name.len());}}
                if best==0{return Err(());}c.at+=best;assign(&mut parts.era,0)?;
            }
            47 => {for _ in 0..width {c.literal(&data.date_separator)?;}}
            58 => {for _ in 0..width {c.literal(&data.time_separator)?;}}
            46 if width==1 && pattern.get(f)==Some(&70) => {
                // A dot preceding optional fractional digits is optional too.
                if text.get(c.at)==Some(&46)||relaxed&&text.get(c.at)==Some(&44){
                    c.at+=1;c.fraction_marker=true;
                    if relaxed&&!text.get(c.at).is_some_and(|unit|digit(*unit)){return Err(());}
                }
            }
            _ => {for _ in 0..width {c.literal(&[unit])?;}}
        }
    }
    if style&TRAILING!=0 {c.whitespace();}
    if c.at!=text.len(){return Err(());}
    if parts.pm.is_some() && parts.hour.is_none(){return Err(());}
    if parts.twelve_hour {
        parts.hour=Some(parts.hour.unwrap_or(0)%12+if parts.pm==Some(true){12}else{0});
    }else if let Some(pm)=parts.pm {
        let h=parts.hour.unwrap_or(0);if (pm&&h<12)||(!pm&&h>=12){return Err(());}
    }
    Ok(parts)
}

fn joined(a:&[u16], b:&[u16])->Vec<u16>{let mut r=a.to_vec();r.push(32);r.extend_from_slice(b);r}

/// Expand standard forms once. `u`/`r` quote a literal UTC indicator for
/// DateTime, while DateTimeOffset uses that indicator to set its offset.
fn expand(requested:&[u16], info:&format::DateFormat, offset:bool)
    -> std::result::Result<(Vec<u16>,format::DateFormat,i32,bool),bool> {
    if requested.len()!=1{return Ok((requested.to_vec(),info.clone(),0,false));}
    let mut data=info.clone();let mut assume=0;let mut utc=false;
    let pattern=match requested[0] {
        100=>data.short_date.clone(),68=>data.long_date.clone(),
        102=>joined(&data.long_date,&data.short_time),70=>data.full.clone(),
        103=>joined(&data.short_date,&data.short_time),71=>joined(&data.short_date,&data.long_time),
        109|77=>data.month_day.clone(),116=>data.short_time.clone(),84=>data.long_time.clone(),
        121|89=>data.year_month.clone(),
        111|79=>{data=format::DateFormat::invariant();units("yyyy'-'MM'-'dd'T'HH':'mm':'ss.fffffffK")},
        115=>{data=format::DateFormat::invariant();units("yyyy'-'MM'-'dd'T'HH':'mm':'ss")},
        117=>{data=format::DateFormat::invariant();utc=offset;units("yyyy'-'MM'-'dd HH':'mm':'ss'Z'")},
        114|82=>{data=format::DateFormat::invariant();utc=offset;units("ddd, dd MMM yyyy HH':'mm':'ss 'GMT'")},
        85=>{if offset{return Err(false);}assume=UNIVERSAL;data.full.clone()},
        _=>return Err(true),
    };
    Ok((pattern,data,assume,utc))
}

impl Runtime {
    pub(crate) fn datetime_parse_interface(&self,e:&ExternalMethod)->Option<bool>{
        if !e.owner.is_builtin()||e.signature.has_this||e.owner.generic_args.len()!=1
            ||!matches!(self.base_type_name(&e.owner).ok().as_deref(),Some("System.IParsable`1"|"System.ISpanParsable`1")){return None;}
        let ty=&e.owner.generic_args[0];if !ty.is_builtin()||!ty.generic_args.is_empty(){return None;}
        match self.base_type_name(ty).ok().as_deref(){Some("System.DateTime")=>Some(false),Some("System.DateTimeOffset")=>Some(true),_=>None}
    }
    pub(crate) fn datetime_static_target(&mut self,target:&CallTarget,constraint:&TypeHandle)->Result<Option<CallTarget>>{
        let CallTarget::External(e)=target else{return Ok(None);};
        let Some(offset)=self.datetime_parse_interface(e)else{return Ok(None);};
        if e.owner.generic_args.first()!=Some(constraint){return Ok(None);}
        let p=self.external_key(e)?.parameter_types.clone();
        if self.datetime_parse_shape(e,&p,p.len(),offset){Ok(Some(target.clone()))}else{Ok(None)}
    }
    fn datetime_parse_shape(&mut self,e:&ExternalMethod,p:&[String],len:usize,offset:bool)->bool{
        if e.signature.has_this||e.signature.explicit_this||e.signature.calling_convention!=0||e.signature.sentinel.is_some()
            ||e.signature.generic_arity!=0||!e.method_args.is_empty()||len!=p.len()
            ||!e.signature.params.iter().all(|sig|self.linq_signature_type_kind(e,sig,0))
            ||!self.linq_signature_type_kind(e,&e.signature.return_type,0){return false;}
        let own=self.base_type_name(&e.owner).ok();
        let name=if offset{"System.DateTimeOffset"}else{"System.DateTime"};
        if own.as_deref()==Some(name)&&!e.owner.generic_args.is_empty(){return false;}
        let input=|s:&str|matches!(s,"System.String"|"System.ReadOnlySpan`1[System.Char]");
        let provider="System.IFormatProvider";let style="System.Globalization.DateTimeStyles";
        let trying=e.name.starts_with("Try");let count=p.len().saturating_sub(usize::from(trying));
        if trying {
            if e.signature.return_type!=TypeSig::Bool||p.last().map(String::as_str)!=Some(&format!("{name}&")){return false;}
        }else{
            let ret=self.resolve_sig(e.assembly,&e.signature.return_type,&e.owner.generic_args,&e.method_args).ok();
            if ret.as_ref().and_then(|r|self.base_type_name(r).ok()).as_deref()!=Some(name){return false;}
        }
        if matches!(own.as_deref(),Some("System.IParsable`1"|"System.ISpanParsable`1")){
            if self.datetime_parse_interface(e)!=Some(offset){return false;}
            let text=if own.as_deref()==Some("System.IParsable`1"){"System.String"}else{"System.ReadOnlySpan`1[System.Char]"};
            return matches!(e.name.as_str(),"Parse"|"TryParse")&&count==2&&p[0]==text&&p[1]==provider;
        }
        match e.name.as_str(){
            "Parse"|"TryParse"=>p.first().is_some_and(|s|input(s))
                &&(count==1&&(trying||p[0]=="System.String")
                    ||count==2&&p[1]==provider
                    ||count==3&&p[1]==provider&&p[2]==style),
            "ParseExact"|"TryParseExact"=>p.first().is_some_and(|s|input(s))
                &&(count==4||count==3&&!trying&&p[0]=="System.String"&&p[1]=="System.String")
                &&(p[1]=="System.String[]"||p[1]==p[0])&&p[2]==provider&&(count==3||p[3]==style),
            _=>false,
        }
    }
    fn datetime_parse_work(&mut self,amount:usize)->VmResult<()> {
        self.steps=self.steps.checked_add(amount as u64).ok_or_else(||Error::ResourceLimit("date parsing work overflow".into()))?;
        if self.config.max_steps.is_some_and(|n|self.steps>n){return Err(Error::ResourceLimit("date parsing execution budget".into()).into());}
        Ok(())
    }
    fn datetime_parse_text(&mut self,value:&Value,span:bool)->VmResult<Vec<u16>>{
        let n=if span{self.span_parts(value)?.3 as usize}else{match self.heap.get(value.as_object()?)?{
            ObjectData::String(text)=>text.len(),_=>return Err(invalid("date parser requires UTF-16 String input").into()),
        }};
        self.datetime_parse_work(n)?;
        self.heap.check_array_allocation_for_type(&TypeHandle::builtin(3),n,1,&Value::I32(0))?;
        Ok(if span{self.span_char_text(value)?}else{self.string_value(value)?})
    }
    fn datetime_parse_admit(&mut self,info:&format::DateFormat,requested:usize,general:bool)->VmResult<()> {
        let patterns=[&info.short_date,&info.long_date,&info.short_time,&info.long_time,&info.month_day,&info.year_month,&info.full,
            &info.date_separator,&info.time_separator,&info.am,&info.pm,&info.era];
        let mut count=requested;
        for value in patterns{count=count.checked_add(value.len()).ok_or_else(||Error::ResourceLimit("date pattern staging overflow".into()))?;}
        for list in [&info.days,&info.abbreviated_days,&info.months,&info.abbreviated_months,&info.genitive_months,&info.abbreviated_genitive_months]{
            for value in list{count=count.checked_add(value.len()).ok_or_else(||Error::ResourceLimit("date name staging overflow".into()))?;}
        }
        // Reserve/admit a conservative bound before constructing alternatives
        // or cloning mutable DateTimeFormatInfo fields. These temporaries must
        // obey the same host limits as a managed character buffer.
        let staging=count.checked_mul(if general{128}else{3}).and_then(|n|n.checked_add(if general{24_000}else{256}))
            .ok_or_else(||Error::ResourceLimit("date parser staging overflow".into()))?;
        self.datetime_parse_work(count)?;
        self.heap.check_array_allocation_for_type(&TypeHandle::builtin(3),staging,1,&Value::I32(0))?;
        Ok(())
    }
    fn datetime_parse_argument_failure(&mut self,trap:&Trap,out_of_range_only:bool)->bool{
        match trap {
            Trap::Exception(_)|Trap::Error(Error::ManagedObject(_))=>{
                let object=match trap{Trap::Exception(object)=>*object,Trap::Error(Error::ManagedObject(error))=>error.object(),_=>unreachable!()};
                let Ok((ty,_,_,_))=self.exception_details(object)else{return false;};
                let expected=self.builtin_type(if out_of_range_only{"System.ArgumentOutOfRangeException"}else{"System.ArgumentException"});
                self.type_assignable(&ty,&expected).unwrap_or(false)
            },
            Trap::Error(error)=>error.managed_type_name()==Some("System.ArgumentOutOfRangeException")
                ||!out_of_range_only&&error.managed_type_name()==Some("System.ArgumentException"),
        }
    }
    pub(super) fn datetime_parse_call(&mut self,e:&ExternalMethod,args:&[Value],offset:bool)->VmResult<Option<Value>>{
        let p=self.external_key(e)?.parameter_types.clone();
        if !self.datetime_parse_shape(e,&p,args.len(),offset){return Err(unsupported(e));}
        let trying=e.name.starts_with("Try");let exact=e.name.ends_with("Exact");
        let count=p.len()-usize::from(trying);let span=p[0]!="System.String";
        let array=exact&&p[1]=="System.String[]";
        let style=if exact&&count==4{args[3].as_i32()?}else if !exact&&count==3{args[2].as_i32()?}else{0};
        if style&!255!=0 || style&LOCAL!=0&&style&UNIVERSAL!=0
            || !offset&&style&ROUNDTRIP!=0&&style&(LOCAL|UNIVERSAL|ADJUST)!=0 || offset&&style&NO_CURRENT!=0 {
            return Err(self.completion_parameter_error("System.ArgumentException",if !offset&&exact{"style"}else{"styles"}));
        }
        let roots=self.transient_roots.len();self.transient_roots.extend_from_slice(args);
        let parsed=(||->VmResult<Parsed<Value>>{
            if !span&&matches!(args[0],Value::Null){
                if trying{return Ok(Err(()));}
                return Err(self.completion_parameter_error("System.ArgumentNullException",if offset{"input"}else{"s"}));
            }
            if exact&&!array&&!span&&matches!(args[1],Value::Null){
                if trying{return Ok(Err(()));}
                return Err(self.completion_parameter_error("System.ArgumentNullException","format"));
            }
            let provider=if exact{&args[2]}else if count>=2{&args[1]}else{&Value::Null};
            let info=self.globalization_date_format(provider)?;
            if let Some(value)=&info.owner{self.transient_roots.push(value.clone());}
            if let Some(value)=&info.calendar{self.transient_roots.push(value.clone());}
            if exact&&array {
                if matches!(args[1],Value::Null){
                    if trying{return Ok(Err(()));}
                    return Err(self.completion_parameter_error("System.ArgumentNullException","formats"));
                }
                let object=args[1].as_object()?;
                let length=match self.heap.get(object)?{ObjectData::Array{elements,..}=>elements.len(),_=>return Err(invalid("date formats require a string array").into())};
                self.datetime_parse_work(length)?;
                if self.datetime_parse_text(&args[0],span)?.is_empty(){return Ok(Err(()));}
                for i in 0..length{
                    let value=self.read_byref(&ManagedByRef::ArrayElement{array:object,index:i})?;
                    if matches!(value,Value::Null){return Ok(Err(()));}
                    let requested=self.datetime_parse_text(&value,false)?;
                    if requested.is_empty(){return Ok(Err(()));}
                    let text=self.datetime_parse_text(&args[0],span)?;
                    if let Ok(value)=self.datetime_parse_exact_text(&text,&requested,&info,style,offset)?{return Ok(Ok(value));}
                }
                return Ok(Err(()));
            }
            let text=self.datetime_parse_text(&args[0],span)?;
            if exact {
                let requested=self.datetime_parse_text(&args[1],span)?;
                self.datetime_parse_exact_text(&text,&requested,&info,style,offset)
            }else{self.datetime_parse_general_text(&text,&info,style,offset)}
        })();
        self.transient_roots.truncate(roots);
        let parsed=parsed?;
        if trying {
            let Value::ByRef(slot)=args.last().unwrap()else{return Err(invalid("date TryParse requires a byref result slot").into());};
            let valid=parsed.is_ok();
            let value=parsed.unwrap_or_else(|_|self.time_value(if offset{"System.DateTimeOffset"}else{"System.DateTime"},0,0,0));
            self.write_byref(slot,value)?;Ok(Some(Value::I32(i32::from(valid))))
        }else{Ok(Some(parsed.map_err(|_|format_error())?))}
    }
    fn datetime_parse_exact_text(&mut self,text:&[u16],requested:&[u16],info:&format::DateFormat,style:i32,offset:bool)->VmResult<Parsed<Value>>{
        if text.is_empty()||requested.is_empty(){return Ok(Err(()));}
        self.datetime_parse_admit(info,requested.len(),false)?;
        let (pattern,data,assume,utc)=match expand(requested,info,offset){Ok(value)=>value,Err(true)=>return Err(format_error().into()),Err(false)=>return Ok(Err(()))};
        self.datetime_parse_work(pattern.len().saturating_add(text.len()))?;
        let mut parts=match custom(text,&pattern,&data,style,false){Ok(p)=>p,Err(_)=>return Ok(Err(()))};
        if utc{parts.offset=Some(0);parts.utc_mark=true;}
        self.datetime_parse_finish(parts,&data,style|assume,offset)
    }
    fn datetime_parse_finish(&mut self,mut p:Parts,data:&format::DateFormat,style:i32,offset:bool)->VmResult<Parsed<Value>>{
        if p.two_digit_year {
            let value=p.year.unwrap_or(0);
            p.year=Some(if let Some(calendar)=&data.calendar{
                match self.calendar_two_digit_year(calendar,value){Ok(v)=>v,Err(error)if self.datetime_parse_argument_failure(&error,true)=>return Ok(Err(())),Err(error)=>return Err(error)}
            }else{if value<=49{2000+value}else{1900+value}});
        }
        let no_date=p.year.is_none()&&p.month.is_none()&&p.day.is_none();
        let no_year=p.year.is_none();
        let mut current=None;
        if no_year&&(!no_date||style&NO_CURRENT==0){
            let now=utc_now()?;
            let offset=self.local_offset_for_utc(now)?;
            let ticks=(now+i64::from(offset)*MINUTE).clamp(0,MAX_DATE);
            let value=self.time_value("System.DateTime",ticks,2,0);
            current=Some(if let Some(calendar)=&data.calendar{
                (self.calendar_date_part(calendar,"GetYear",&value)?,self.calendar_date_part(calendar,"GetMonth",&value)?,self.calendar_date_part(calendar,"GetDayOfMonth",&value)?)
            }else{date_parts(ticks)?});
        }
        let year=p.year.unwrap_or(current.map(|v|v.0).unwrap_or(1));
        let month=p.month.unwrap_or(if no_date{current.map(|v|v.1).unwrap_or(1)}else{1});
        let day=p.day.unwrap_or(if no_date{current.map(|v|v.2).unwrap_or(1)}else{1});
        let (hour,minute,second)=(p.hour.unwrap_or(0),p.minute.unwrap_or(0),p.second.unwrap_or(0));
        if !(0..24).contains(&hour)||!(0..60).contains(&minute)||!(0..60).contains(&second){return Ok(Err(()));}
        // GregorianCalendar overrides the internal TryToDateTime fast path;
        // even a managed subclass's public ToDateTime override is not invoked
        // by CoreCLR parsing. ToFourDigitYear remains genuinely virtual above.
        let callback_calendar=if let Some(calendar)=&data.calendar{
            let actual=self.value_type(calendar)?;let gregorian=self.builtin_type("System.Globalization.GregorianCalendar");
            if self.type_assignable(&actual,&gregorian)?{None}else{Some(calendar)}
        }else{None};
        let mut ticks=if let Some(calendar)=callback_calendar{
            let a=[year,month,day,hour,minute,second,0,p.era.unwrap_or(0)].map(Value::I32);
            let time=match self.calendar_to_datetime(calendar,&a){Ok(value)=>value,Err(error)if self.datetime_parse_argument_failure(&error,false)=>return Ok(Err(())),Err(error)=>return Err(error)};
            self.time_get(&time,TICKS)?
        }else{
            let date=match date_ticks(year,month,day){Ok(v)=>v,Err(_)=>return Ok(Err(()))};
            date+i64::from(hour)*HOUR+i64::from(minute)*MINUTE+i64::from(second)*SECOND
        };
        ticks=match ticks.checked_add(p.fraction.unwrap_or(0)).filter(|t|(0..=MAX_DATE).contains(t)){Some(v)=>v,None=>return Ok(Err(()))};
        if p.weekday.is_some_and(|day|day!=((ticks/DAY+1)%7)as i32){return Ok(Err(()));}
        if offset {
            let minutes=match p.offset{Some(value)=>value,None=>if style&UNIVERSAL!=0{0}else{self.local_offset_for_wall(ticks)?}};
            let utc=ticks-i64::from(minutes)*MINUTE;
            if !(0..=MAX_DATE).contains(&utc){return Ok(Err(()));}
            let (value,minutes)=if style&ADJUST!=0{(utc,0)}else{(ticks,minutes)};
            return Ok(Ok(self.time_value("System.DateTimeOffset",value,0,minutes)));
        }
        if let Some(minutes)=p.offset {
            if style&ADJUST!=0||style&ROUNDTRIP!=0&&p.utc_mark{
                let mut utc=ticks-i64::from(minutes)*MINUTE;
                if utc<0{utc+=DAY;}
                if !(0..=MAX_DATE).contains(&utc){return Ok(Err(()));}
                return Ok(Ok(self.time_value("System.DateTime",utc,1,0)));
            }
            return self.datetime_parse_to_local(ticks,minutes,no_date);
        }
        if style&UNIVERSAL!=0 {
            if style&ADJUST!=0{return Ok(Ok(self.time_value("System.DateTime",ticks,1,0)));}
            return self.datetime_parse_to_local(ticks,0,no_date);
        }
        if style&LOCAL!=0 {
            if style&ADJUST!=0{
                let minutes=self.local_offset_for_wall(ticks)?;
                let mut utc=ticks-i64::from(minutes)*MINUTE;
                if utc<0{utc+=DAY;}
                if !(0..=MAX_DATE).contains(&utc){return Ok(Err(()));}
                return Ok(Ok(self.time_value("System.DateTime",utc,1,0)));
            }
            return Ok(Ok(self.time_value("System.DateTime",ticks,2,0)));
        }
        Ok(Ok(self.time_value("System.DateTime",ticks,0,0)))
    }
    fn datetime_parse_to_local(&mut self,ticks:i64,minutes:i32,time_only:bool)->VmResult<Parsed<Value>>{
        let utc=ticks-i64::from(minutes)*MINUTE;
        if ticks<DAY {
            let wall=if time_only{let now=utc_now()?;let offset=self.local_offset_for_utc(now)?;(now+i64::from(offset)*MINUTE).clamp(0,MAX_DATE)}else{ticks};
            let local_offset=self.local_offset_for_wall(wall)?;
            let mut local=utc+i64::from(local_offset)*MINUTE;
            if local<0{local+=DAY;}
            if !(0..=MAX_DATE).contains(&local){return Ok(Err(()));}
            return Ok(Ok(self.time_value("System.DateTime",local,2,0)));
        }
        if !(0..=MAX_DATE).contains(&utc){
            let local=utc+i64::from(self.local_offset_for_wall(ticks)?)*MINUTE;
            if !(0..=MAX_DATE).contains(&local){return Ok(Err(()));}
            return Ok(Ok(self.time_value("System.DateTime",local,2,0)));
        }
        let raw=utc+i64::from(self.local_offset_for_utc(utc)?)*MINUTE;
        if !(0..=MAX_DATE).contains(&raw){return Ok(Err(()));}
        let(local,_,ambiguous)=self.local_from_utc(utc)?;
        Ok(Ok(self.time_value("System.DateTime",local,2,i32::from(ambiguous))))
    }

    /// General parsing is organized as complete grammar alternatives, with no
    /// regex backtracking, culture-independent month/day guessing, or host CLR.
    fn datetime_parse_general_text(&mut self,text:&[u16],info:&format::DateFormat,style:i32,offset:bool)->VmResult<Parsed<Value>>{
        let mut text=trim(text,true,true);
        // CoreCLR accepts trailing U+0000 after complete general date strings.
        while text.last()==Some(&0){text=&text[..text.len()-1];text=trim(text,true,true);}
        if text.is_empty(){return Ok(Err(()));}
        self.datetime_parse_admit(info,0,true)?;
        let mut candidates:Vec<Vec<u16>>=Vec::new();
        let mut add=|value:Vec<u16>|{if !candidates.contains(&value){candidates.push(value);}};
        // The common ISO forms are first. K is optional and remembers Z versus
        // an explicit +00:00; permissive widths are confined to general Parse.
        for pattern in ["yyyy'-'MM'-'dd'T'HH':'mm':'ss.FFFFFFFK","yyyy'-'MM'-'dd'T'HH':'mmK","yyyy'-'MM'-'dd'T'HH':'mm':'ssK","yyyy'-'MM'-'ddK"]{add(units(pattern));}
        for p in [&info.full,&info.long_date,&info.short_date,&info.year_month,&info.month_day,&info.long_time,&info.short_time]{add(p.clone());}
        for standard in ["ddd, dd MMM yyyy HH':'mm':'ss 'GMT'","ddd, dd MMM yyyy HH':'mm':'ss K"]{add(units(standard));}
        // Read the numeric field order from the actual culture pattern. Do not
        // accept US-style dates as an alternative for a day-first culture.
        let mut order=Vec::new();let mut quote=None;let mut escape=false;
        for &unit in &info.short_date{
            if escape{escape=false;continue;}if unit==92{escape=true;continue;}
            if matches!(unit,39|34){if quote==Some(unit){quote=None;}else if quote.is_none(){quote=Some(unit);}continue;}
            if quote.is_none()&&matches!(unit,121|77|100)&&!order.contains(&unit){order.push(unit);}
        }
        if order.len()!=3{order=vec![77,100,121];}
        let sequence=|order:&[u16],sep:&str|{
            let fields:Vec<_>=order.iter().map(|u|match *u{121=>"yyyy",77=>"MM",_=>"dd"}).collect();
            units(&fields.join(sep))
        };
        let mut dates=Vec::new();
        for sep in ["'/'","'-'","'.'","/"] {
            dates.push(sequence(&order,sep));dates.push(sequence(&[121,77,100],sep));
            // An explicit trailing year retains the culture's month/day order.
            // The original year-first alternative still owns two-digit years.
            if order[0]==121{dates.push(sequence(&[order[1],order[2],121],sep));}
        }
        if order[0]==121{dates.push(units("yyyy MMM dd"));dates.push(units("yyyy MMMM dd"));}
        for pattern in ["dd MMM yyyy","dd MMMM yyyy","MMM dd yyyy","MMMM dd yyyy","MMM dd, yyyy","MMMM dd, yyyy","yyyy MMM dd","yyyy MMMM dd","dd-MMM-yyyy","dd-MMMM-yyyy","yyyy'-'MM","yyyy'/'MM","MMM yyyy","MMMM yyyy","yyyy MMM","yyyy MMMM","dd MMM","dd MMMM","MMM dd","MMMM dd"] {dates.push(units(pattern));}
        let two:Vec<_>=order.iter().copied().filter(|u|*u!=121).collect();
        for sep in ["'/'","'-'","'.'","/"]{dates.push(sequence(&two,sep));}
        dates.push(info.short_date.clone());dates.push(info.long_date.clone());
        let times=["HH':'mm':'ss.FFFFFFFK","HH':'mm':'ssK","HH':'mmK","h':'mm':'ss.FFFFFFF ttK","h':'mm':'ss ttK","h':'mm ttK","h ttK"];
        for date in &dates{add(date.clone());}
        for time in &times{add(units(time));}
        for date in &dates{for time in &times{add(joined(date,&units(time)));}}
        // General date strings can spell the weekday, with an optional comma.
        // Its value is checked against the computed date, not discarded.
        let initial=candidates.len().min(48);
        for i in 0..initial{let pattern=candidates[i].clone();for prefix in ["ddd, ","dddd, ","ddd ","dddd "]{
            let mut value=units(prefix);value.extend_from_slice(&pattern);candidates.push(value);
        }}
        self.datetime_parse_work(candidates.iter().map(Vec::len).sum())?;
        for pattern in candidates {
            self.datetime_parse_work(text.len().saturating_add(pattern.len()))?;
            let first_digits=text.iter().take_while(|c|digit(**c)).count();
            if pattern.first()==Some(&121)&&first_digits<3&&order[0]!=121
                &&text.get(first_digits).is_some_and(|c|matches!(c,45|46|47))
                &&text.get(first_digits+1).is_some_and(|c|digit(*c)){continue;}
            let mut parsed=match custom(text,&pattern,info,style|LEADING|TRAILING|INNER,true){Ok(value)=>value,Err(_)=>continue};
            // RFC's literal GMT denotes UTC in the permissive grammar.
            if pattern.ends_with(&units("'GMT'")){parsed.offset=Some(0);parsed.utc_mark=true;}
            // Once a complete culture grammar matched, semantic failures such
            // as an invalid calendar date are final. Retrying another numeric
            // order would change the date and repeat user Calendar callbacks.
            return self.datetime_parse_finish(parsed,info,style,offset);
        }
        Ok(Err(()))
    }
}
