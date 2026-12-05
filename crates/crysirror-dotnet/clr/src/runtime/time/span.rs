//! TimeSpan text contracts over UTF-16. Parsing never delegates to a host CLR.
//! Standard parsing retains the distinct constant and culture grammars; custom
//! parsing tracks each component once, and formatting publishes only complete
//! output. Work and staging sizes are admitted before allocation or writes.
use super::*;

#[derive(Clone, Copy, Debug)]
enum TextFailure { Format, Overflow, Utf8Char }
type TextResult<T> = std::result::Result<T, TextFailure>;
impl TextFailure {
    fn runtime(self, vm: &mut Runtime) -> Trap {
        match self {
            Self::Format => format_error().into(),
            Self::Overflow => overflow().into(),
            Self::Utf8Char => vm.completion_parameter_error("System.ArgumentOutOfRangeException", "ch"),
        }
    }
}

fn digit(unit: u16) -> bool { (48..=57).contains(&unit) }
fn whitespace(unit: u16) -> bool {
    matches!(unit, 9..=13 | 32 | 0x85 | 0xa0 | 0x1680 | 0x2000..=0x200a | 0x2028 | 0x2029 | 0x202f | 0x205f | 0x3000)
}
fn trim(mut text: &[u16], constant: bool) -> &[u16] {
    let white = |unit| if constant { matches!(unit, 9 | 32) } else { whitespace(unit) };
    while text.first().is_some_and(|unit| white(*unit)) { text = &text[1..]; }
    while text.last().is_some_and(|unit| white(*unit)) { text = &text[..text.len()-1]; }
    text
}

#[derive(Clone, Copy, Default, Debug)]
struct Number { value: i64, digits: usize, leading: usize }
fn number(text: &[u16]) -> TextResult<Number> {
    if text.is_empty() { return Err(TextFailure::Format); }
    let mut n = Number::default();
    for &unit in text {
        if !digit(unit) { return Err(TextFailure::Format); }
        if n.value == 0 && unit == 48 { n.leading += 1; }
        n.value = n.value.checked_mul(10).and_then(|v|v.checked_add(i64::from(unit - 48)))
            .filter(|value| *value <= 0x0fff_ffff).ok_or(TextFailure::Overflow)?;
        n.digits += 1;
    }
    Ok(n)
}
fn fraction(n: Number, constant: bool) -> TextResult<i64> {
    if constant && n.digits > 7 { return Err(TextFailure::Format); }
    if n.digits <= 7 { return Ok(n.value * 10i64.pow((7-n.digits) as u32)); }
    if n.value == 0 || n.leading > 7 { return Ok(0); }
    if n.leading == 0 || n.value > 0x0fff_ffff { return Err(TextFailure::Overflow); }
    let extra = n.digits - 7;
    if extra > 10 { return Ok(0); }
    let divisor = 10i64.pow(extra as u32);
    Ok((n.value + divisor/2)/divisor)
}
fn total(d: i64, h: i64, m: i64, s: i64, f: i64, negative: bool, custom: bool) -> TextResult<i64> {
    if d > 10_675_199 || h > 23 || m > 59 || s > 59 { return Err(TextFailure::Overflow); }
    let whole = i128::from(d)*i128::from(DAY)+i128::from(h)*i128::from(HOUR)
        +i128::from(m)*i128::from(MINUTE)+i128::from(s)*i128::from(SECOND);
    // CoreCLR 8's custom AssumeNegative path checks the whole milliseconds,
    // then negates the fraction-completed signed value unchecked. The exact
    // min-value cusp is recorded independently in ExactRange, not inferred
    // from the interpreter. Other parsers apply the final signed range check.
    let magnitude = whole + i128::from(f);
    if custom && negative && whole <= i128::from(i64::MAX) {
        return Ok((magnitude as i64).wrapping_neg());
    }
    i64::try_from(if negative { -magnitude } else { magnitude }).map_err(|_|TextFailure::Overflow)
}

fn constant_parse(input:&[u16])->TextResult<i64>{
    let input=trim(input,true);
    let (negative,input)=if input.first()==Some(&45){(true,&input[1..])}else{(false,input)};
    let read=|at:&mut usize|->TextResult<i64>{
        let start=*at;while *at<input.len()&&digit(input[*at]){*at+=1;}
        Ok(number(&input[start..*at])?.value)
    };
    let mut at=0;let first=read(&mut at)?;
    if at==input.len(){return total(first,0,0,0,0,negative,false);}
    if !matches!(input[at],46|58){return Err(if first>10_675_199{TextFailure::Overflow}else{TextFailure::Format});}
    let (days,hours)=if input[at]==46{at+=1;if first>10_675_199{return Err(TextFailure::Overflow);}(first,read(&mut at)?)}
        else{(0,first)};
    if hours>23{return Err(TextFailure::Overflow);}
    if input.get(at)!=Some(&58){return Err(TextFailure::Format);}at+=1;
    let minutes=read(&mut at)?;if minutes>59{return Err(TextFailure::Overflow);}
    let (mut seconds,mut fractional)=(0,0);
    if at<input.len(){
        if input[at]!=58{return Err(TextFailure::Format);}at+=1;
        if input.get(at)!=Some(&46){seconds=read(&mut at)?;if seconds>59{return Err(TextFailure::Overflow);}}
        if input.get(at)==Some(&46){
            at+=1;let start=at;
            while at<input.len()&&digit(input[at])&&at-start<7{fractional=fractional*10+i64::from(input[at]-48);at+=1;}
            fractional*=10i64.pow((7-(at-start))as u32);
        }
    }
    if at!=input.len(){return Err(TextFailure::Format);}
    total(days,hours,minutes,seconds,fractional,negative,false)
}

/// Splitting has a fixed component bound. Long digit runs are scanned without
/// allocating or exponentiating by their untrusted length.
fn standard_parse(input: &[u16], format: Option<u16>, decimal: &[u16]) -> TextResult<i64> {
    let constant = format.is_some_and(|f| matches!(f, 99 | 116 | 84));
    if constant{return constant_parse(input);}
    let input = trim(input, constant);
    let (negative, input) = if input.first() == Some(&45) {(true,&input[1..])}else{(false,input)};
    if input.is_empty() || !input.first().is_some_and(|unit| digit(*unit)) { return Err(TextFailure::Format); }
    let mut values = [Number::default(); 5];
    let mut separators: [&[u16]; 5] = [&[]; 5];
    let mut count = 0;
    let mut cursor = 0;
    while cursor < input.len() {
        if count == values.len() || !digit(input[cursor]) { return Err(TextFailure::Format); }
        let start = cursor;
        while cursor < input.len() && digit(input[cursor]) { cursor += 1; }
        values[count] = number(&input[start..cursor])?;
        let start = cursor;
        while cursor < input.len() && !digit(input[cursor]) { cursor += 1; }
        separators[count] = &input[start..cursor];
        count += 1;
    }
    let get = |index: usize| values[index].value;
    let mut overflowed = false;
    let mut attempt = |d:i64,h:i64,m:i64,s:i64,frac:Option<Number>| -> Option<i64> {
        let f = match frac {Some(n)=>match fraction(n,constant){Ok(f)=>f,Err(TextFailure::Overflow)=>{overflowed=true;return None;},Err(_)=>return None},None=>0};
        match total(d,h,m,s,f,negative,false) {Ok(n)=>Some(n),Err(TextFailure::Overflow)=>{overflowed=true;None},Err(_)=>None}
    };
    let full = format == Some(71);
    // Invariant and localized patterns are separate complete alternatives:
    // fr-FR accepts d.h:m:s.f and d:h:m:s,f, but not d.h:m:s,f.
    let patterns: &[(&[u16], &[u16])] = if constant { &[(&[46], &[46])] }
        else if format.is_some() { &[(&[58], decimal)] }
        else { &[(&[46], &[46]), (&[58], decimal)] };
    for &(day_separator, frac_separator) in patterns {
        if !full && count == 1 && separators[0].is_empty() {
            if let Some(t)=attempt(get(0),0,0,0,None){return Ok(t);}
        }
        if !full && count == 2 && separators[0]==[58] && separators[1].is_empty() {
            if let Some(t)=attempt(0,get(0),get(1),0,None){return Ok(t);}
        }
        if !full && count == 3 && separators[0]==[58] && separators[1]==[58]
            && (separators[2].is_empty() || (constant && separators[2]==[46])) {
            if let Some(t)=attempt(0,get(0),get(1),get(2),None){return Ok(t);}
        }
        if !full && count == 3 && separators[0]==day_separator && separators[1]==[58] && separators[2].is_empty() {
            if let Some(t)=attempt(get(0),get(1),get(2),0,None){return Ok(t);}
        }
        if !full && count == 3 && separators[0]==[58] && separators[1].starts_with(&[58])
            && &separators[1][1..]==frac_separator && separators[2].is_empty() {
            if let Some(t)=attempt(0,get(0),get(1),0,Some(values[2])){return Ok(t);}
        }
        if !full && count == 4 && separators[0]==[58] && separators[1]==[58]
            && separators[2]==frac_separator && separators[3].is_empty() {
            if let Some(t)=attempt(0,get(0),get(1),get(2),Some(values[3])){return Ok(t);}
        }
        if !full && count == 4 && separators[0]==day_separator && separators[1]==[58]
            && separators[2]==[58] && (separators[3].is_empty() || (constant && separators[3]==[46])) {
            if let Some(t)=attempt(get(0),get(1),get(2),get(3),None){return Ok(t);}
        }
        if !full && count == 4 && separators[0]==day_separator && separators[1]==[58]
            && separators[2].starts_with(&[58]) && &separators[2][1..]==frac_separator && separators[3].is_empty() {
            if let Some(t)=attempt(get(0),get(1),get(2),0,Some(values[3])){return Ok(t);}
        }
        if count == 5 && separators[0]==day_separator && separators[1]==[58] && separators[2]==[58]
            && separators[3]==frac_separator && separators[4].is_empty() {
            if let Some(t)=attempt(get(0),get(1),get(2),get(3),Some(values[4])){return Ok(t);}
        }
    }
    if overflowed {Err(TextFailure::Overflow)}else{Err(TextFailure::Format)}
}

fn quoted<'a>(format: &'a [u16], cursor: &mut usize, mut emit: impl FnMut(&'a [u16])->TextResult<()>) -> TextResult<()> {
    let quote=format[*cursor]; *cursor+=1;
    while *cursor < format.len() {
        let unit=format[*cursor];
        if unit==quote {*cursor+=1;return Ok(());}
        if unit==92 {
            *cursor+=1;
            if *cursor==format.len(){return Err(TextFailure::Format);}
        }
        emit(&format[*cursor..*cursor+1])?; *cursor+=1;
    }
    Err(TextFailure::Format)
}
fn component(unit:u16)->Option<usize>{match unit{100=>Some(0),104=>Some(1),109=>Some(2),115=>Some(3),102|70=>Some(4),_=>None}}
fn custom_parse(input:&[u16],format:&[u16],negative:bool)->TextResult<i64>{
    let mut parts=[0i64;5];let mut seen=[false;5];let(mut f,mut at)=(0,0);
    while f<format.len(){
        let unit=format[f];
        if unit==39||unit==34 {
            quoted(format,&mut f,|literal|{if input.get(at..at+literal.len())!=Some(literal){return Err(TextFailure::Format);}at+=literal.len();Ok(())})?;
            continue;
        }
        if unit==92 {
            f+=1;if f==format.len()||input.get(at)!=format.get(f){return Err(TextFailure::Format);}at+=1;f+=1;continue;
        }
        if unit==37 {
            f+=1;if f==format.len()||format[f]==37{return Err(TextFailure::Format);}continue;
        }
        let index=component(unit).ok_or(TextFailure::Format)?;
        if seen[index]{return Err(TextFailure::Format);}seen[index]=true;
        let mut width=1;while format.get(f+width)==Some(&unit){width+=1;}f+=width;
        let max_width=if index==0{8}else if index==4{7}else{2};
        if width>max_width{return Err(TextFailure::Format);}
        let (minimum,maximum)=if unit==70{(0,width)}else if width==1&&index!=4{(1,max_width)}else{(width,width)};
        let start=at;
        while at<input.len()&&at-start<maximum&&digit(input[at]){at+=1;}
        let consumed=at-start;if consumed<minimum{return Err(TextFailure::Format);}
        if consumed>0 {
            let n=number(&input[start..at])?;
            parts[index]=if index==4{n.value*10i64.pow((7-consumed)as u32)}else{n.value};
        }
    }
    if at!=input.len(){return Err(TextFailure::Format);}
    total(parts[0],parts[1],parts[2],parts[3],parts[4],negative,true)
}

fn custom_visit(ticks:i64,pattern:&[u16],emit:&mut dyn FnMut(&[u16])->TextResult<()>)->TextResult<()> {
    let magnitude=i128::from(ticks).abs();
    let parts=[magnitude/i128::from(DAY),magnitude/i128::from(HOUR)%24,magnitude/i128::from(MINUTE)%60,
               magnitude/i128::from(SECOND)%60,magnitude%i128::from(SECOND)];
    let mut cursor=0;
    while cursor<pattern.len(){
        let unit=pattern[cursor];
        if unit==39||unit==34 {quoted(pattern,&mut cursor,|literal|emit(literal))?;continue;}
        if unit==92 {cursor+=1;if cursor==pattern.len(){return Err(TextFailure::Format);}emit(&pattern[cursor..cursor+1])?;cursor+=1;continue;}
        if unit==37 {
            cursor+=1;if cursor==pattern.len()||pattern[cursor]==37{return Err(TextFailure::Format);}
            custom_visit(ticks,&pattern[cursor..cursor+1],emit)?;cursor+=1;continue;
        }
        let part=component(unit).ok_or(TextFailure::Format)?;
        let mut width=1;while pattern.get(cursor+width)==Some(&unit){width+=1;}cursor+=width;
        if width>if part==0{8}else if part==4{7}else{2}{return Err(TextFailure::Format);}
        let mut buffer=[48u16;20];
        let mut value=parts[part]as u64;
        if part==4 {value/=10u64.pow((7-width)as u32);}
        let mut start=buffer.len();
        loop {start-=1;buffer[start]=48+(value%10)as u16;value/=10;if value==0{break;}}
        let size=if part==4{width}else{width.max(buffer.len()-start)};
        start=buffer.len()-size;let mut end=buffer.len();
        if unit==70 {while end>start&&buffer[end-1]==48{end-=1;}}
        emit(&buffer[start..end])?;
    }
    Ok(())
}

fn standard_visit(ticks:i64,code:u16,decimal:&[u16],mut emit:impl FnMut(&[u16])->TextResult<()>)->TextResult<()> {
    let magnitude=i128::from(ticks).abs();
    let (d,h,m,s,f)=(magnitude/i128::from(DAY),magnitude/i128::from(HOUR)%24,
        magnitude/i128::from(MINUTE)%60,magnitude/i128::from(SECOND)%60,magnitude%i128::from(SECOND));
    // This ASCII prefix has a fixed maximum (20 units). It never contains
    // unbounded guest text; the locale separator is emitted independently.
    let sign=if ticks<0{"-"}else{""};
    let prefix=if code==71 {format!("{sign}{d}:{h:02}:{m:02}:{s:02}")}
        else if code==103 {if d!=0{format!("{sign}{d}:{h}:{m:02}:{s:02}")}else{format!("{sign}{h}:{m:02}:{s:02}")}}
        else if d!=0{format!("{sign}{d}.{h:02}:{m:02}:{s:02}")}
        else{format!("{sign}{h:02}:{m:02}:{s:02}")};
    let mut buffer=[0u16;32];for(i,b)in prefix.bytes().enumerate(){buffer[i]=u16::from(b);}emit(&buffer[..prefix.len()])?;
    if f!=0||code==71 {
        emit(if matches!(code,103|71){decimal}else{&[46]})?;
        let mut digits=[48u16;7];let mut value=f as u64;
        for digit in digits.iter_mut().rev(){*digit=48+(value%10)as u16;value/=10;}
        let mut end=7;if code==103{while end>0&&digits[end-1]==48{end-=1;}}
        emit(&digits[..end])?;
    }
    Ok(())
}

impl Runtime {
    pub(super) fn timespan_parse_interface(&self,e:&ExternalMethod)->bool {
        e.owner.is_builtin()&&!e.signature.has_this&&e.owner.generic_args.len()==1
            &&matches!(self.base_type_name(&e.owner).ok().as_deref(),Some("System.IParsable`1"|"System.ISpanParsable`1"))
            &&e.owner.generic_args[0].is_builtin()&&e.owner.generic_args[0].generic_args.is_empty()
            &&self.base_type_name(&e.owner.generic_args[0]).ok().as_deref()==Some("System.TimeSpan")
    }
    pub(crate) fn timespan_static_target(&mut self,target:&CallTarget,constraint:&TypeHandle)->Result<Option<CallTarget>>{
        let CallTarget::External(e)=target else{return Ok(None);};
        if !self.timespan_parse_interface(e)||e.owner.generic_args.first()!=Some(constraint){return Ok(None);}
        let parameters=self.external_key(e)?.parameter_types.clone();
        if parameters.len()>3{return Ok(None);}
        let arguments=[Value::Null,Value::Null,Value::Null];
        if self.timespan_valid_shape(e,&parameters,&arguments[..parameters.len()]){Ok(Some(target.clone()))}else{Ok(None)}
    }
    fn timespan_work(&mut self,count:usize)->VmResult<()> {
        self.steps=self.steps.checked_add(count as u64).ok_or_else(||Error::ResourceLimit("TimeSpan text work overflow".into()))?;
        if self.config.max_steps.is_some_and(|limit|self.steps>limit){return Err(Error::ResourceLimit("TimeSpan text execution budget".into()).into());}
        Ok(())
    }
    fn timespan_text_input(&mut self,value:&Value,is_span:bool)->VmResult<Vec<u16>> {
        let count=if is_span{self.span_parts(value)?.3 as usize}else{match self.heap.get(value.as_object()?)?{
            ObjectData::String(text)=>text.len(),_=>return Err(invalid("TimeSpan text must be a String").into()),
        }};
        self.timespan_work(count)?;
        self.heap.check_array_allocation_for_type(&TypeHandle::builtin(3),count,1,&Value::I32(0))?;
        Ok(if is_span{self.span_char_text(value)?}else{self.string_value(value)?})
    }
    fn timespan_valid_shape(&mut self,e:&ExternalMethod,p:&[String],args:&[Value])->bool {
        if self.base_type_name(&e.owner).ok().as_deref()==Some("System.TimeSpan")&&!e.owner.generic_args.is_empty(){return false;}
        if e.signature.explicit_this||e.signature.calling_convention!=0||e.signature.sentinel.is_some()
            ||e.signature.generic_arity!=0||!e.method_args.is_empty()
            ||args.len()!=p.len()+usize::from(e.signature.has_this)
            ||!e.signature.params.iter().all(|sig|self.linq_signature_type_kind(e,sig,0))
            ||!self.linq_signature_type_kind(e,&e.signature.return_type,0){return false;}
        let input=|name:&str|matches!(name,"System.String"|"System.ReadOnlySpan`1[System.Char]");
        let provider="System.IFormatProvider";let style="System.Globalization.TimeSpanStyles";
        if matches!(self.base_type_name(&e.owner).ok().as_deref(),Some("System.IParsable`1"|"System.ISpanParsable`1")){
            if !self.timespan_parse_interface(e){return false;}
            let text=if self.base_type_name(&e.owner).ok().as_deref()==Some("System.IParsable`1"){"System.String"}else{"System.ReadOnlySpan`1[System.Char]"};
            if !((e.name=="Parse"&&p==[text,provider])||(e.name=="TryParse"&&p==[text,provider,"System.TimeSpan&"])){return false;}
        }
        let ret=self.resolve_sig(e.assembly,&e.signature.return_type,&e.owner.generic_args,&e.method_args).ok();
        match e.name.as_str(){
            "ToString"=>e.signature.has_this&&ret==Some(TypeHandle::builtin(14))
                &&(p.is_empty()||p==["System.String"]||p==["System.String",provider]),
            "TryFormat"=>e.signature.has_this&&e.signature.return_type==TypeSig::Bool
                &&(p==["System.Span`1[System.Char]","System.Int32&","System.ReadOnlySpan`1[System.Char]",provider]
                   ||p==["System.Span`1[System.Byte]","System.Int32&","System.ReadOnlySpan`1[System.Char]",provider]),
            "Parse"=>!e.signature.has_this&&ret.as_ref().is_some_and(|ty|self.base_type_name(ty).ok().as_deref()==Some("System.TimeSpan"))
                &&p.first().is_some_and(|ty|input(ty))&&((p.len()==1&&p[0]=="System.String")||(p.len()==2&&p[1]==provider)),
            "TryParse"=>!e.signature.has_this&&e.signature.return_type==TypeSig::Bool
                &&p.first().is_some_and(|ty|input(ty))&&p.last().map(String::as_str)==Some("System.TimeSpan&")
                &&(p.len()==2||(p.len()==3&&p[1]==provider)),
            "ParseExact"|"TryParseExact"=>{
                let trying=e.name=="TryParseExact";let count=p.len().saturating_sub(usize::from(trying));
                !e.signature.has_this&&p.first().is_some_and(|ty|input(ty))&&(count==3||count==4)
                    &&(trying||p[0]=="System.String"||count==4)
                    &&(p[1]=="System.String[]"||(p[0]=="System.String"&&p[1]=="System.String")
                        ||(p[0]=="System.ReadOnlySpan`1[System.Char]"&&p[1]==p[0]))
                    &&p[2]==provider&&(count==3||p[3]==style)
                    &&if trying {e.signature.return_type==TypeSig::Bool&&p.last().map(String::as_str)==Some("System.TimeSpan&")}
                    else{ret.as_ref().is_some_and(|ty|self.base_type_name(ty).ok().as_deref()==Some("System.TimeSpan"))}
            },
            _=>false,
        }
    }
    pub(super) fn timespan_text_call(&mut self,e:&ExternalMethod,args:&[Value])->VmResult<Option<Value>> {
        let p=self.external_key(e)?.parameter_types.clone();
        if !self.timespan_valid_shape(e,&p,args){return Err(unsupported(e));}
        if matches!(e.name.as_str(),"ToString"|"TryFormat"){return self.timespan_format_call(e,args,&p);}
        let trying=e.name.starts_with("Try");let exact=e.name.ends_with("Exact");
        let is_span=p[0]!="System.String";let array=exact&&p[1]=="System.String[]";
        let count=p.len()-usize::from(trying);
        let style=if exact&&count==4{args[3].as_i32()?}else{0};
        // Invalid styles throw before touching input, provider, or the out slot.
        if !(0..=1).contains(&style){return Err(self.completion_parameter_error("System.ArgumentException","styles"));}
        let result:TextResult<i64>=(||->VmResult<TextResult<i64>>{
            if !is_span&&matches!(args[0],Value::Null){
                if trying{return Ok(Err(TextFailure::Format));}
                return Err(self.completion_parameter_error("System.ArgumentNullException","input"));
            }
            if exact&&matches!(args[1],Value::Null){
                if trying{return Ok(Err(TextFailure::Format));}
                return Err(self.completion_parameter_error("System.ArgumentNullException",if array{"formats"}else{"format"}));
            }
            let provider=if exact{&args[2]}else if count==2{&args[1]}else{&Value::Null};
            if !exact {
                let mut input=self.timespan_text_input(&args[0],is_span)?;
                if trim(&input,false).is_empty(){return Ok(Err(TextFailure::Format));}
                let decimal=self.globalization_timespan_decimal(provider)?;
                if is_span{input=self.timespan_text_input(&args[0],true)?;}
                return Ok(standard_parse(&input,None,&decimal));
            }
            if array {
                if self.timespan_text_input(&args[0],is_span)?.is_empty(){return Ok(Err(TextFailure::Format));}
                let object=args[1].as_object()?;
                let length=match self.heap.get(object)?{ObjectData::Array{elements,..}=>elements.len(),_=>return Err(invalid("TimeSpan formats must be a string array").into())};
                self.timespan_work(length)?;
                for index in 0..length {
                    // An earlier format's GetFormat callback may replace a
                    // later array element. Read each element when attempted.
                    let format=self.read_byref(&ManagedByRef::ArrayElement{array:object,index})?;
                    if matches!(format,Value::Null){return Ok(Err(TextFailure::Format));}
                    let fmt=self.timespan_text_input(&format,false)?;
                    if fmt.is_empty(){return Ok(Err(TextFailure::Format));}
                    if let Ok(value)=self.timespan_parse_exact(&args[0],is_span,&fmt,provider,style!=0)?{return Ok(Ok(value));}
                }
                Ok(Err(TextFailure::Format))
            }else{
                let fmt=self.timespan_text_input(&args[1],is_span)?;
                self.timespan_parse_exact(&args[0],is_span,&fmt,provider,style!=0)
            }
        })()?;
        if trying {
            let Value::ByRef(slot)=args.last().unwrap()else{return Err(invalid("TimeSpan.TryParse requires an out slot").into());};
            let value=self.time_value("System.TimeSpan",result.unwrap_or(0),0,0);self.write_byref(slot,value)?;
            Ok(Some(Value::I32(i32::from(result.is_ok()))))
        }else{let ticks=result.map_err(|error|error.runtime(self))?;Ok(Some(self.time_value("System.TimeSpan",ticks,0,0)))}
    }
    fn timespan_parse_exact(&mut self,input:&Value,is_span:bool,fmt:&[u16],provider:&Value,negative:bool)->VmResult<TextResult<i64>>{
        if fmt.is_empty(){return Ok(Err(TextFailure::Format));}
        if fmt.len()==1 {
            if !matches!(fmt[0],99|116|84|103|71){return Ok(Err(TextFailure::Format));}
            let mut text=self.timespan_text_input(input,is_span)?;
            if matches!(fmt[0],103|71)&&trim(&text,false).is_empty(){return Ok(Err(TextFailure::Format));}
            let decimal=if matches!(fmt[0],103|71){self.globalization_timespan_decimal(provider)?}else{vec![46]};
            if is_span&&matches!(fmt[0],103|71){text=self.timespan_text_input(input,true)?;}
            Ok(standard_parse(&text,Some(fmt[0]),&decimal))
        }else{let text=self.timespan_text_input(input,is_span)?;Ok(custom_parse(&text,fmt,negative))}
    }
    fn timespan_format_call(&mut self,e:&ExternalMethod,args:&[Value],p:&[String])->VmResult<Option<Value>>{
        let ticks=self.timespan_ticks(&args[0])?;let trying=e.name=="TryFormat";
        let format_value=if trying{Some(&args[3])}else{args.get(1)};
        let mut pattern=match format_value{Some(value)if !matches!(value,Value::Null)=>self.timespan_text_input(value,trying)?,_=>vec![]};
        let code=if pattern.is_empty(){Some(99)}else if pattern.len()==1{Some(pattern[0])}else{None};
        if code.is_some_and(|c|!matches!(c,99|116|84|103|71)){return Err(format_error().into());}
        let provider=if trying{&args[4]}else{args.get(2).unwrap_or(&Value::Null)};
        let decimal=if code.is_none()||matches!(code,Some(103|71)){self.globalization_timespan_decimal(provider)?}else{vec![46]};
        // The standard format character was selected before GetFormat. Custom
        // spans, however, are read by the custom formatter after that callback.
        if trying&&code.is_none(){pattern=self.timespan_text_input(&args[3],true)?;}
        let utf8=trying&&p[0].contains("Byte");
        let mut length=0usize;
        let mut measure=|text:&[u16]|->TextResult<()>{
            for &unit in text {
                let add=if utf8{char::from_u32(u32::from(unit)).ok_or(TextFailure::Utf8Char)?.len_utf8()}else{1};
                length=length.checked_add(add).ok_or(TextFailure::Overflow)?;
            }
            Ok(())
        };
        let measured=if let Some(code)=code{standard_visit(ticks,code,&decimal,&mut measure)}else{custom_visit(ticks,&pattern,&mut measure)};
        measured.map_err(|error|error.runtime(self))?;
        self.timespan_work(length)?;
        let capacity=if trying{Some(self.span_parts(&args[1])?.3 as usize)}else{None};
        if let Some(capacity)=capacity{
            if length>capacity{
                let Value::ByRef(slot)=&args[2]else{return Err(invalid("TimeSpan.TryFormat written slot").into());};
                self.write_byref(slot,Value::I32(0))?;return Ok(Some(Value::I32(0)));
            }
        }else{self.heap.check_string_allocation(length)?;}
        self.heap.check_array_allocation_for_type(&TypeHandle::builtin(if utf8{5}else{3}),length,1,&Value::I32(0))?;
        let mut output=Vec::new();output.try_reserve_exact(length).map_err(|error|Error::ResourceLimit(error.to_string()))?;
        let mut emit=|text:&[u16]|->TextResult<()>{
            if utf8{for &unit in text{let point=char::from_u32(u32::from(unit)).ok_or(TextFailure::Utf8Char)?;let mut buffer=[0;4];output.extend(point.encode_utf8(&mut buffer).bytes().map(u16::from));}}
            else{output.extend_from_slice(text);}Ok(())
        };
        if let Some(code)=code{standard_visit(ticks,code,&decimal,&mut emit)}else{custom_visit(ticks,&pattern,&mut emit)}.map_err(|error|error.runtime(self))?;
        if trying {
            // No writes occur on insufficient capacity or a malformed format.
            // The destination can alias the format's backing array safely.
            let values:Vec<_>=output.into_iter().map(|unit|Value::I32(i32::from(unit))).collect();
            self.span_write_values(&args[1],0,&values)?;
            let Value::ByRef(slot)=&args[2]else{return Err(invalid("TimeSpan.TryFormat written slot").into());};
            self.write_byref(slot,Value::I32(length as i32))?;Ok(Some(Value::I32(1)))
        }else{Ok(Some(Value::Object(self.string_utf16(output)?)))}
    }
}
