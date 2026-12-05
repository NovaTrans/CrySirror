//! TimeZoneInfo identities and bounded host TZif timezone services.
//! Managed objects own weakly indexed immutable descriptors; statics retain only
//! the canonical UTC/local objects. Collection releases other descriptors.
use super::*;
use std::sync::Arc;
use std::io::Read;
mod tzif;
#[cfg(test)]
mod tests;

const ZONE: &str = "System.TimeZoneInfo";
const UTC_CACHE: u32 = 0xfb78_0001;
const LOCAL_CACHE: u32 = 0xfb78_0002;
const MAX_DESCRIPTORS: usize = 2048;
const MAX_DESCRIPTOR_BYTES: usize = 16*1024*1024;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Zone {
    id: String,
    id_units: Vec<u16>,
    names: Option<[Vec<u16>;3]>,
    iana: bool,
    table: tzif::Table,
}
impl Zone {
    fn fixed(id:String,offset:i32,names:Option<[String;3]>,iana:bool)->Self {
        let id_units=id.encode_utf16().collect();
        let names=names.map(|names|names.map(|name|name.encode_utf16().collect()));
        Self{id,id_units,names,iana,table:tzif::Table::fixed(offset)}
    }
    fn bytes(&self)->usize{self.id.len()+self.id_units.len()*2+self.names.as_ref().map_or(0,|n|n.iter().map(|name|name.len()*2).sum())+self.table.bytes()+std::mem::size_of::<Self>()}
}

#[derive(Default)]
pub(crate) struct State { objects: HashMap<ObjectRef,Arc<Zone>> }
impl State {
    pub(crate) fn prune(&mut self,heap:&crate::heap::Heap){self.objects.retain(|object,_|heap.is_live(*object));}
}

fn error(ty:&str,message:&str)->Error{managed(ty,message)}
fn argument(vm:&mut Runtime,parameter:&str)->Trap{vm.completion_parameter_error("System.ArgumentException",parameter)}
fn null(vm:&mut Runtime,parameter:&str)->Trap{vm.completion_parameter_error("System.ArgumentNullException",parameter)}
fn unsupported_zone(e:&ExternalMethod)->Trap{Error::Unsupported(format!("TimeZoneInfo overload {} {:?}",e.name,e.signature)).into()}

fn read_file(path:&std::path::Path)->Result<Vec<u8>>{
    let file=std::fs::File::open(path).map_err(|e|error(if e.kind()==std::io::ErrorKind::PermissionDenied{"System.Security.SecurityException"}else{"System.TimeZoneNotFoundException"},"Cannot open the requested host timezone"))?;
    let mut bytes=Vec::new();
    file.take((tzif::MAX_FILE+1) as u64).read_to_end(&mut bytes).map_err(|_|error("System.InvalidTimeZoneException","Cannot read host timezone"))?;
    if bytes.len()>tzif::MAX_FILE{return Err(error("System.InvalidTimeZoneException","Host timezone exceeds the bounded TZif profile"));}
    Ok(bytes)
}
fn zone_root()->std::path::PathBuf{
    std::env::var_os("TZDIR").map(std::path::PathBuf::from).unwrap_or_else(||std::path::PathBuf::from("/usr/share/zoneinfo"))
}
fn valid_id(id:&str)->bool{
    !id.is_empty()&&id.len()<=255&&!id.contains(['\0','\\',':'])&&!id.starts_with('/')
        &&id.split('/').all(|part|!part.is_empty()&&part!="."&&part!="..")
}
fn system_zone(id:&str)->Result<Zone>{
    if id.eq_ignore_ascii_case("UTC") {
        return Ok(Zone::fixed("UTC".into(),0,Some(["(UTC) Coordinated Universal Time".into(),"Coordinated Universal Time".into(),"Coordinated Universal Time".into()]),true));
    }
    if !valid_id(id){return Err(error("System.TimeZoneNotFoundException","Invalid timezone identifier"));}
    #[cfg(not(unix))]
    {let _=id;Err(Error::Unsupported("IANA TZif discovery requires a Unix host timezone database; Windows registry zones are not in this profile".into()))}
    #[cfg(unix)]
    {
        let bytes=read_file(&zone_root().join(id))?;
        Ok(Zone{id:id.into(),id_units:id.encode_utf16().collect(),names:None,iana:true,table:tzif::parse(&bytes)?})
    }
}
fn local_zone()->Result<Zone>{
    match load_local_zone(){
        Err(error) if matches!(error.managed_type_name(),Some("System.TimeZoneNotFoundException"|"System.InvalidTimeZoneException"|"System.Security.SecurityException"))=>system_zone("UTC"),
        result=>result,
    }
}
fn load_local_zone()->Result<Zone>{
    #[cfg(not(unix))]
    {Err(Error::Unsupported("Local timezone discovery requires the Unix TZif host profile".into()))}
    #[cfg(unix)]
    {
        if let Some(value)=std::env::var_os("TZ") {
            let text=value.to_str().ok_or_else(||Error::Unsupported("A non-UTF8 TZ environment value is outside the timezone profile".into()))?;
            let text=text.strip_prefix(':').unwrap_or(text);
            if text.is_empty(){return system_zone("UTC");}
            if text.starts_with('/') {
                let bytes=read_file(std::path::Path::new(text))?;
                let id=std::path::Path::new(text).strip_prefix(zone_root()).ok().and_then(|p|p.to_str()).unwrap_or("Local").to_owned();
                let id_units=id.encode_utf16().collect();
                return Ok(Zone{id,id_units,names:None,iana:true,table:tzif::parse(&bytes)?});
            }
            return system_zone(text);
        }
        let path=std::path::Path::new("/etc/localtime");
        let bytes=read_file(path)?;
        let linked=std::fs::canonicalize(path).ok();
        let id=linked.as_ref().and_then(|p|p.strip_prefix(zone_root()).ok()).and_then(|p|p.to_str()).unwrap_or("Local").to_owned();
        let id_units=id.encode_utf16().collect();
        Ok(Zone{id,id_units,names:None,iana:true,table:tzif::parse(&bytes)?})
    }
}

impl Runtime {
    fn timezone_work(&mut self,work:usize)->Result<()> {
        self.steps=self.steps.checked_add(work as u64).and_then(|n|n.checked_add(1)).ok_or_else(||Error::ResourceLimit("Timezone work overflow".into()))?;
        if self.config.max_steps.is_some_and(|limit|self.steps>limit){return Err(Error::ResourceLimit("Timezone execution budget".into()));}
        Ok(())
    }
    fn timezone_new(&mut self,zone:Zone)->Result<Value>{
        let domain=self.domain.as_mut().expect("active managed domain");
        domain.time_zone_state.prune(&domain.heap);
        let retained:usize=domain.time_zone_state.objects.values().map(|zone|zone.bytes()).sum();
        if domain.time_zone_state.objects.len()>=MAX_DESCRIPTORS||retained.saturating_add(zone.bytes())>MAX_DESCRIPTOR_BYTES {
            return Err(Error::ResourceLimit("TimeZoneInfo descriptor budget exceeded".into()));
        }
        self.timezone_work(zone.table.transitions.len()+zone.table.kinds.len()+zone.id.len())?;
        self.time_zone_state.objects.try_reserve(1).map_err(|e|Error::ResourceLimit(e.to_string()))?;
        let ty=self.builtin_type(ZONE);
        let object=self.heap.allocate(ObjectData::Instance{ty,fields:crate::value::FieldMap::new()})?;
        self.time_zone_state.objects.insert(object,Arc::new(zone));
        Ok(Value::Object(object))
    }
    fn timezone_cache(&mut self,local:bool)->Result<Value>{
        let owner=self.builtin_type(ZONE);let key=field(&owner,if local{LOCAL_CACHE}else{UTC_CACHE});
        if let Some(value)=self.statics.get(&key){return Ok(value.clone());}
        let zone=if local{local_zone()?}else{system_zone("UTC")?};
        let value=self.timezone_new(zone)?;self.statics.insert(key,value.clone());Ok(value)
    }
    fn timezone_kind(&mut self,value:&Value)->Result<i32>{
        let utc=self.timezone_cache(false)?;if *value==utc{return Ok(1);}
        let owner=self.builtin_type(ZONE);
        Ok(if self.statics.get(&field(&owner,LOCAL_CACHE))==Some(value){2}else{0})
    }
    fn timezone_data(&self,value:&Value)->Result<Arc<Zone>>{
        let object=value.as_object()?;
        if !self.heap.is_live(object){return Err(invalid("TimeZoneInfo receiver is not live"));}
        self.time_zone_state.objects.get(&object).cloned().ok_or_else(||invalid("TimeZoneInfo receiver has no admitted timezone descriptor"))
    }
    pub(crate) fn local_offset_for_utc(&mut self,ticks:i64)->Result<i32>{
        let value=self.timezone_cache(true)?;let zone=self.timezone_data(&value)?;
        Ok(zone.table.at((ticks-UNIX_TICKS).div_euclid(SECOND)).offset)
    }
    pub(crate) fn local_offset_for_wall(&mut self,ticks:i64)->Result<i32>{self.local_offset_for_wall_prefer(ticks,false)}
    pub(crate) fn local_offset_for_wall_prefer(&mut self,ticks:i64,ambiguous_dst:bool)->Result<i32>{
        let value=self.timezone_cache(true)?;let zone=self.timezone_data(&value)?;
        Ok(zone.table.wall(ticks,ambiguous_dst).offset)
    }
    pub(crate) fn local_from_utc(&mut self,ticks:i64)->Result<(i64,i32,bool)>{
        let value=self.timezone_cache(true)?;let zone=self.timezone_data(&value)?;
        let kind=zone.table.at((ticks-UNIX_TICKS).div_euclid(SECOND));
        let wall=(ticks+i64::from(kind.offset)*MINUTE).clamp(0,MAX_DATE);
        let ambiguous=kind.daylight&&zone.table.candidates(wall).len()>1;
        Ok((wall,kind.offset,ambiguous))
    }
    pub(crate) fn local_is_daylight(&mut self,ticks:i64,ambiguous_dst:bool)->Result<bool>{
        let value=self.timezone_cache(true)?;let zone=self.timezone_data(&value)?;
        Ok(zone.table.wall(ticks,ambiguous_dst).daylight)
    }
}

fn get(vm:&mut Runtime,value:&Value,parameter:&str)->VmResult<Arc<Zone>>{
    if matches!(value,Value::Null){return Err(null(vm,parameter));}
    Ok(vm.timezone_data(value)?)
}
fn text(vm:&mut Runtime,value:&Value,parameter:&str)->VmResult<String>{
    if matches!(value,Value::Null){return Err(null(vm,parameter));}
    let units=vm.string_value(value)?;
    String::from_utf16(&units).map_err(|_|error("System.TimeZoneNotFoundException","A timezone identifier cannot name a host path with unpaired UTF-16 surrogates").into())
}
fn find(vm:&mut Runtime,value:&Value)->VmResult<Value>{
    let id=text(vm,value,"id")?;
    if id.eq_ignore_ascii_case("UTC"){return Ok(vm.timezone_cache(false)?);}
    let zone=system_zone(&id)?;Ok(vm.timezone_new(zone)?)
}
fn shape(vm:&mut Runtime,e:&ExternalMethod,args:&[Value])->Result<bool>{
    if !e.owner.is_builtin()||!e.owner.generic_args.is_empty()||e.signature.explicit_this
        ||e.signature.calling_convention!=0||e.signature.sentinel.is_some()||e.signature.generic_arity!=0||!e.method_args.is_empty()
        ||args.len()!=e.signature.params.len()+usize::from(e.signature.has_this)
        ||!e.signature.params.iter().all(|sig|vm.linq_signature_type_kind(e,sig,0))
        ||!vm.linq_signature_type_kind(e,&e.signature.return_type,0){return Ok(false);}
    let p=vm.external_key(e)?.parameter_types.clone();
    let ret=vm.resolve_sig(e.assembly,&e.signature.return_type,&e.owner.generic_args,&e.method_args)?;
    let ret=vm.type_name(&ret)?;
    let static_method=!e.signature.has_this;
    let date=|p:&str|matches!(p,"System.DateTime"|"System.DateTimeOffset");
    let valid=match e.name.as_str(){
        "get_Utc"|"get_Local"=>static_method&&p.is_empty()&&ret==ZONE,
        "ClearCachedData"=>static_method&&p.is_empty()&&ret=="System.Void",
        "FindSystemTimeZoneById"=>static_method&&p==["System.String"]&&ret==ZONE,
        "TryFindSystemTimeZoneById"=>static_method&&p==["System.String","System.TimeZoneInfo&"]&&ret=="System.Boolean",
        "CreateCustomTimeZone"=>static_method&&ret==ZONE&&(p==["System.String","System.TimeSpan","System.String","System.String"]
            ||p==["System.String","System.TimeSpan","System.String","System.String","System.String","System.TimeZoneInfo+AdjustmentRule[]"]
            ||p==["System.String","System.TimeSpan","System.String","System.String","System.String","System.TimeZoneInfo+AdjustmentRule[]","System.Boolean"]),
        "get_Id"|"get_DisplayName"|"get_StandardName"|"get_DaylightName"|"ToString"=>!static_method&&p.is_empty()&&ret=="System.String",
        "get_BaseUtcOffset"=>!static_method&&p.is_empty()&&ret=="System.TimeSpan",
        "get_SupportsDaylightSavingTime"|"get_HasIanaId"=>!static_method&&p.is_empty()&&ret=="System.Boolean",
        "GetUtcOffset"=>!static_method&&p.len()==1&&date(&p[0])&&ret=="System.TimeSpan",
        "IsDaylightSavingTime"|"IsAmbiguousTime"=>!static_method&&p.len()==1&&date(&p[0])&&ret=="System.Boolean",
        "IsInvalidTime"=>!static_method&&p==["System.DateTime"]&&ret=="System.Boolean",
        "GetAmbiguousTimeOffsets"=>!static_method&&p.len()==1&&date(&p[0])&&ret=="System.TimeSpan[]",
        "HasSameRules"=>!static_method&&p==[ZONE]&&ret=="System.Boolean",
        "Equals"=>!static_method&&(p==[ZONE]||p==["System.Object"])&&ret=="System.Boolean",
        "GetHashCode"=>!static_method&&p.is_empty()&&ret=="System.Int32",
        "ConvertTime"=>static_method&&((p.len()==2&&date(&p[0])&&p[1]==ZONE&&ret==p[0])||(p==["System.DateTime",ZONE,ZONE]&&ret=="System.DateTime")),
        "ConvertTimeFromUtc"=>static_method&&p==["System.DateTime",ZONE]&&ret=="System.DateTime",
        "ConvertTimeToUtc"=>static_method&&(p==["System.DateTime"]||p==["System.DateTime",ZONE])&&ret=="System.DateTime",
        "ConvertTimeBySystemTimeZoneId"=>static_method&&((p.len()==2&&date(&p[0])&&p[1]=="System.String"&&ret==p[0])||(p==["System.DateTime","System.String","System.String"]&&ret=="System.DateTime")),
        "GetAdjustmentRules"=>!static_method&&p.is_empty()&&ret=="System.TimeZoneInfo+AdjustmentRule[]",
        _=>false,
    };Ok(valid)
}

fn convert(vm:&mut Runtime,time:&Value,source:Option<&Value>,destination:&Value)->VmResult<Value>{
    let ticks=vm.time_get(time,TICKS)?;
    let actual=vm.base_type_name(&vm.time_record(time)?.ty)?;
    if actual!="System.DateTimeOffset"{if let Some(source)=source{get(vm,source,"sourceTimeZone")?;}}
    let target=get(vm,destination,"destinationTimeZone")?;
    if actual=="System.DateTimeOffset"{
        let utc=ticks-vm.time_get(time,OFFSET)?*MINUTE;
        let offset=target.table.at((utc-UNIX_TICKS).div_euclid(SECOND)).offset;
        let wall=utc+i64::from(offset)*MINUTE;
        return Ok(if wall<0{vm.time_value("System.DateTimeOffset",0,0,0)}else if wall>MAX_DATE{vm.time_value("System.DateTimeOffset",MAX_DATE,0,0)}else{vm.time_value("System.DateTimeOffset",wall,0,offset)});
    }
    let kind=vm.time_get(time,KIND)? as i32;
    let automatic;
    let source=if let Some(source)=source{source}else{automatic=vm.timezone_cache(kind!=1)?;&automatic};
    let from=get(vm,source,"sourceTimeZone")?;
    let from_kind=vm.timezone_kind(source)?;
    if kind!=0&&kind!=from_kind{return Err(argument(vm,"sourceTimeZone"));}
    if from.table.candidates(ticks).is_empty(){return Err(argument(vm,"dateTime"));}
    let offset=from.table.wall(ticks,kind==2&&vm.time_get(time,OFFSET)?!=0).offset;
    let utc=ticks-i64::from(offset)*MINUTE;
    let actual=target.table.at((utc-UNIX_TICKS).div_euclid(SECOND));
    let wall=(utc+i64::from(actual.offset)*MINUTE).clamp(0,MAX_DATE);
    let kind=vm.timezone_kind(destination)?;
    let ambiguous=kind==2&&actual.daylight&&target.table.candidates(wall).len()>1;
    Ok(vm.time_value("System.DateTime",wall,kind,i32::from(ambiguous)))
}

pub(super) fn call(vm:&mut Runtime,e:&ExternalMethod,args:&[Value])->VmResult<Option<Value>>{
    if !shape(vm,e,args)?{return Err(unsupported_zone(e));}
    // Explicit roots survive allocations performed while resolving UTC/local or
    // allocating an exception, including calls made directly from host tests.
    let roots=args.iter().filter_map(|v|if let Value::Object(o)=v{Some(vm.heap.root(*o))}else{None}).collect::<Result<Vec<_>>>()?;
    let _roots=roots;
    vm.timezone_work(args.len())?;
    let n=e.name.as_str();
    if n=="get_Utc"||n=="get_Local"{return Ok(Some(vm.timezone_cache(n=="get_Local")?));}
    if n=="ClearCachedData"{let owner=vm.builtin_type(ZONE);vm.statics.remove(&field(&owner,LOCAL_CACHE));return Ok(None);}
    if n=="FindSystemTimeZoneById"{return Ok(Some(find(vm,&args[0])?));}
    if n=="TryFindSystemTimeZoneById"{
        let result=find(vm,&args[0]);
        let value=match result{Ok(value)=>Some(value),Err(Trap::Error(Error::Managed{ref type_name,..})) if type_name=="System.TimeZoneNotFoundException"=>None,Err(e)=>return Err(e)};
        let Value::ByRef(output)=&args[1]else{return Err(invalid("Timezone output must be byref").into())};
        vm.write_byref(output,value.clone().unwrap_or(Value::Null))?;return Ok(Some(Value::I32(i32::from(value.is_some()))));
    }
    if n=="CreateCustomTimeZone"{
        if matches!(args[0],Value::Null){return Err(null(vm,"id"));}
        let id_units=vm.string_value(&args[0])?;
        if id_units.is_empty(){return Err(argument(vm,"id"));}
        let offset=vm.timespan_ticks(&args[1])?;
        if !(-14*HOUR..=14*HOUR).contains(&offset){return Err(vm.completion_parameter_error("System.ArgumentOutOfRangeException","baseUtcOffset"));}
        if offset%MINUTE!=0{return Err(argument(vm,"baseUtcOffset"));}
        let name=|vm:&mut Runtime,value:&Value|->Result<Vec<u16>>{if matches!(value,Value::Null){Ok(Vec::new())}else{vm.string_value(value)}};
        let display=name(vm,&args[2])?;let standard=name(vm,&args[3])?;
        let daylight=if args.len()==7&&args[6].as_i32()?!=0{"GMT".encode_utf16().collect()}else if args.len()>=6{name(vm,&args[4])?}else{standard.clone()};
        if args.len()>=6&&!matches!(args[5],Value::Null)&&!vm.array_elements(&args[5])?.is_empty(){return Err(Error::Unsupported("Custom TimeZoneInfo adjustment-rule construction is outside the fixed-zone profile".into()).into());}
        let zone=Zone{id:String::from_utf16_lossy(&id_units),id_units,names:Some([display,standard,daylight]),iana:false,table:tzif::Table::fixed((offset/MINUTE) as i32)};
        return Ok(Some(vm.timezone_new(zone)?));
    }
    if matches!(n,"ConvertTime"|"ConvertTimeFromUtc"|"ConvertTimeToUtc"|"ConvertTimeBySystemTimeZoneId"){
        let result=match n{
            "ConvertTime"=>convert(vm,&args[0],if args.len()==3{Some(&args[1])}else{None},args.last().unwrap())?,
            "ConvertTimeFromUtc"=>{
                let utc=vm.timezone_cache(false)?;convert(vm,&args[0],Some(&utc),&args[1])?
            },
            "ConvertTimeToUtc"=>{
                let utc=vm.timezone_cache(false)?;convert(vm,&args[0],args.get(1),&utc)?
            },
            _=>{
                let destination=find(vm,args.last().unwrap())?;let _target_root=vm.heap.root(destination.as_object()?)?;
                let source=if args.len()==3{
                    let id=text(vm,&args[1],"id")?;
                    let local=vm.timezone_cache(true)?;
                    if vm.time_get(&args[0],KIND)?==2&&vm.timezone_data(&local)?.id.eq_ignore_ascii_case(&id){Some(local)}else{Some(find(vm,&args[1])?)}
                }else{None};
                convert(vm,&args[0],source.as_ref(),&destination)?
            }
        };return Ok(Some(result));
    }
    let receiver=&args[0];let zone=get(vm,receiver,"timeZone")?;
    let value=match n{
        "get_Id"=>Value::Object(vm.string_utf16(zone.id_units.clone())?),
        "get_DisplayName"|"get_StandardName"|"get_DaylightName"|"ToString"=>{
            let names=zone.names.as_ref().ok_or_else(||Error::Unsupported("Localized system timezone names require a CLDR/ICU display-name provider; TZif abbreviations are not display names".into()))?;
            Value::Object(vm.string_utf16(names[match n{"get_StandardName"=>1,"get_DaylightName"=>2,_=>0}].clone())?)
        },
        "get_BaseUtcOffset"=>vm.time_value("System.TimeSpan",i64::from(zone.table.base())*MINUTE,0,0),
        "get_SupportsDaylightSavingTime"=>Value::I32(i32::from(zone.table.supports_dst())),
        "get_HasIanaId"=>Value::I32(i32::from(zone.iana)),
        "GetHashCode"=>{
            let id=Value::Object(vm.string_utf16(zone.id_units.clone())?);let _id_root=vm.heap.root(id.as_object()?)?;
            Value::I32(vm.globalization_hash_ordinal_ignore_case_string(&id)?)
        },
        "Equals"|"HasSameRules"=>{
            if matches!(args[1],Value::Null){if n=="HasSameRules"{return Err(null(vm,"other"));}Value::I32(0)}else{
                let equal=if let Ok(other)=vm.timezone_data(&args[1]){
                    zone.table.same_rules(&other.table)&&(n=="HasSameRules"||vm.globalization_ordinal_ignore_case_units(&zone.id_units,&other.id_units)?)
                }else{false};
                Value::I32(i32::from(equal))
            }
        },
        "GetAdjustmentRules"=>{
            if zone.table.supports_dst()||!zone.table.transitions.is_empty(){return Err(Error::Unsupported("Synthesizing CLR AdjustmentRule objects from TZif historical transitions is outside this profile".into()).into());}
            let ty=vm.builtin_type("System.TimeZoneInfo+AdjustmentRule");Value::Object(vm.make_array(ty,Vec::new())?)
        },
        "GetUtcOffset"|"IsInvalidTime"|"IsAmbiguousTime"|"IsDaylightSavingTime"|"GetAmbiguousTimeOffsets"=>{
            vm.timezone_work(zone.table.transitions.len()+zone.table.kinds.len())?;
            let time=&args[1];let ticks=vm.time_get(time,TICKS)?;
            let dto=vm.base_type_name(&vm.time_record(time)?.ty)?=="System.DateTimeOffset";
            let kind=if dto{0}else{vm.time_get(time,KIND)? as i32};
            let receiver_kind=vm.timezone_kind(receiver)?;
            if n=="IsInvalidTime"&&(kind==1||kind==2&&receiver_kind!=2){return Ok(Some(Value::I32(0)));}
            let utc=if dto{Some(ticks-vm.time_get(time,OFFSET)?*MINUTE)}else if kind==1{Some(ticks)}else if kind==2&&receiver_kind!=2{
                let local=vm.timezone_cache(true)?;let local=vm.timezone_data(&local)?;
                Some(ticks-i64::from(local.table.wall(ticks,vm.time_get(time,OFFSET)?!=0).offset)*MINUTE)
            }else{None};
            let actual=utc.map(|utc|zone.table.at((utc-UNIX_TICKS).div_euclid(SECOND)));
            let wall=utc.map_or(ticks,|utc|(utc+i64::from(actual.unwrap().offset)*MINUTE).clamp(0,MAX_DATE));
            let candidates=zone.table.candidates(wall);
            let ambiguous=if matches!(n,"IsAmbiguousTime"|"GetAmbiguousTimeOffsets"){zone.table.ambiguous_offsets(wall)}else{Vec::new()};
            match n{
                "GetUtcOffset"=>{
                    let offset=actual.unwrap_or_else(||zone.table.wall(wall,kind==2&&vm.time_get(time,OFFSET).unwrap_or(0)!=0)).offset;
                    vm.time_value("System.TimeSpan",i64::from(offset)*MINUTE,0,0)
                },
                "IsInvalidTime"=>Value::I32(i32::from(candidates.is_empty())),
                "IsAmbiguousTime"=>Value::I32(i32::from(ambiguous.len()>1)),
                "IsDaylightSavingTime"=>Value::I32(i32::from(actual.unwrap_or_else(||zone.table.wall(wall,kind==2&&vm.time_get(time,OFFSET).unwrap_or(0)!=0)).daylight)),
                _=>{
                    if ambiguous.len()<2{return Err(argument(vm,if dto{"dateTimeOffset"}else{"dateTime"}));}
                    let ty=vm.builtin_type("System.TimeSpan");
                    let values=ambiguous.iter().map(|kind|vm.time_value("System.TimeSpan",i64::from(kind.offset)*MINUTE,0,0)).collect();
                    Value::Object(vm.make_array(ty,values)?)
                }
            }
        },
        _=>return Err(unsupported_zone(e)),
    };Ok(Some(value))
}
