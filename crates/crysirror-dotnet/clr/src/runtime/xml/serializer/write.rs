use super::*;
fn operation(vm:&mut Runtime,w:&Value,action:impl FnOnce(&mut Runtime)->VmResult<()>)->VmResult<()>{
    if matches!(int(vm,w,STATE)?,5|6){set(vm,w,STATE,Value::I32(6))?;return Err(state_error("The XML writer is closed or in an error state.").into());}
    let result=action(vm);
    if result.is_err(){set(vm,w,STATE,Value::I32(6))?;}result
}
fn attribute(vm:&mut Runtime,w:&Value,name:&str,ns:&str,value:&str)->VmResult<()>{
    let spaces=writer::namespaces(vm,w)?;
    let prefix=if ns.is_empty(){String::new()}else{
        spaces.iter().find(|(prefix,uri)|!prefix.is_empty()&&*uri==ns).map(|(p,_)|p.clone()).unwrap_or_else(||{
            // XmlWellFormedWriter's generated prefix follows the namespace
            // declarations already installed on the active writer.
            let mut n=spaces.keys().filter(|p|!p.is_empty()&&p.as_str()!="xml"&&p.as_str()!="xmlns").count()+1;
            loop{let p=format!("p{n}");if !spaces.contains_key(&p){break p;}n+=1;}
        })
    };
    operation(vm,w,|vm|writer::attribute(vm,w,&prefix,name,Some(ns),value))
}
fn nil(vm:&mut Runtime,w:&Value)->VmResult<()>{attribute(vm,w,"nil",XSI,"true")}
fn raw(vm:&mut Runtime,node:&Node,value:&Value)->VmResult<Value>{
    if matches!(value,Value::Null){return Ok(Value::Null);}
    if vm.is_value_type(&node.ty)? {return Ok(vm.unbox_for_type(value.clone(),&node.ty)?);}
    if !vm.assignable(value,&node.ty)?{return Err(managed("System.InvalidCastException","Object has the wrong XML serializer type.").into());}
    if matches!(node.kind,Kind::Object{..})&&vm.value_type(value)?!=node.ty{
        return Err(mapping("The runtime object type was not expected by the XML mapping.").into());
    }
    Ok(value.clone())
}
fn item_at(vm:&Runtime,value:&Value,index:usize)->Result<Value>{
    match vm.heap.get(value.as_object()?)?{ObjectData::Array{elements,..}=>elements.get(index).ok_or_else(||invalid("XML array index")),_=>Err(invalid("XML array value"))}
}
fn array_length(vm:&Runtime,value:&Value)->Result<usize>{
    match vm.heap.get(value.as_object()?)?{ObjectData::Array{elements,lengths,lower_bounds,..}if lengths.len()==1&&lower_bounds==&[0]=>Ok(elements.len()),_=>Err(invalid("XML serializer requires a vector array"))}
}
fn array_items(vm:&mut Runtime,plan:&Plan,w:&Value,value:&Value,item:&Element,depth:usize)->VmResult<()>{
    if matches!(value,Value::Null){return Ok(());}
    let count=array_length(vm,value)?;
    for index in 0..count{
        let mark=vm.transient_roots.len();
        let current=item_at(vm,value,index)?;vm.transient_roots.push(current.clone());
        let outcome=element(vm,plan,w,&current,item,None,false,depth);
        vm.transient_roots.truncate(mark);outcome?;safe_point(vm)?;
    }
    Ok(())
}
fn element(vm:&mut Runtime,plan:&Plan,w:&Value,input:&Value,mapping:&Element,item_override:Option<&Element>,root:bool,depth:usize)->VmResult<()>{
    native_scope(vm, |vm| element_body(vm,plan,w,input,mapping,item_override,root,depth))
}
fn element_body(vm:&mut Runtime,plan:&Plan,w:&Value,input:&Value,mapping:&Element,item_override:Option<&Element>,root:bool,depth:usize)->VmResult<()>{
    work(vm,1)?;
    if depth>=vm.config.max_frames{return Err(Error::ResourceLimit("XmlSerializer graph depth exceeds the configured frame budget".into()).into());}
    let mark=vm.transient_roots.len();vm.transient_roots.push(input.clone());
    let result=(||{
        let mut node=&plan.nodes[mapping.node];
        let nullable=matches!(node.kind,Kind::Nullable(_));
        let mut value=raw(vm,node,input)?;
        if let Kind::Nullable(inner)=node.kind {
            if !matches!(value,Value::Null){let (present,inner_value)=vm.nullable_parts(&value)?;value=if present{inner_value}else{Value::Null};}
            node=&plan.nodes[inner];
        }
        vm.transient_roots.push(value.clone());
        if matches!(value,Value::Null)&&!root&&!mapping.nullable{return Ok(());}
        let spaces=writer::namespaces(vm,w)?;
        let prefix=spaces.iter().find(|(_,ns)|*ns==&mapping.ns).map(|(p,_)|p.clone()).unwrap_or_default();
        operation(vm,w,|vm|writer::start_element(vm,w,&prefix,&mapping.name,Some(&mapping.ns)))?;
        if root&&!plan.primitive&&!((nullable||matches!(node.kind,Kind::Enumeration{..}))&&!matches!(value,Value::Null)) {
            let spaces=writer::namespaces(vm,w)?;
            if spaces.get("xsi").map(String::as_str)!=Some(XSI){operation(vm,w,|vm|writer::attribute(vm,w,"xmlns","xsi",Some(parser::XMLNS),XSI))?;}
            if spaces.get("xsd").map(String::as_str)!=Some(XSD){operation(vm,w,|vm|writer::attribute(vm,w,"xmlns","xsd",Some(parser::XMLNS),XSD))?;}
        }
        if matches!(value,Value::Null){if mapping.nullable{nil(vm,w)?;}operation(vm,w,|vm|writer::end_element(vm,w,false))?;return Ok(());}
        match &node.kind{
            Kind::Scalar|Kind::Enumeration{..}=>{
                let text=scalar::render(vm,node,&value)?;
                if !text.is_empty(){operation(vm,w,|vm|writer::write_text(vm,w,&text,false))?;}
            }
            Kind::Array(item)=>array_items(vm,plan,w,&value,item_override.unwrap_or(item),depth+1)?,
            Kind::Object{members,..}=>{
                for member in members.iter().filter(|m|m.attribute){
                    let member_mark=vm.transient_roots.len();
                    let result=(||{
                        let value=metadata::read_member(vm,&value,member)?;vm.transient_roots.push(value.clone());
                        if matches!(value,Value::Null){return Ok(());}
                        let text=scalar::render(vm,&plan.nodes[member.element.node],&value)?;
                        attribute(vm,w,&member.element.name,&member.element.ns,&text)
                    })();
                    vm.transient_roots.truncate(member_mark);result?;safe_point(vm)?;
                }
                for member in members.iter().filter(|m|!m.attribute){
                    let member_mark=vm.transient_roots.len();
                    let result=(||{
                        let child=metadata::read_member(vm,&value,member)?;vm.transient_roots.push(child.clone());
                        if member.flat {array_items(vm,plan,w,&child,member.item.as_ref().ok_or_else(||invalid("XML flat array mapping"))?,depth+1)}
                        else {element(vm,plan,w,&child,&member.element,member.item.as_ref(),false,depth+1)}
                    })();
                    vm.transient_roots.truncate(member_mark);result?;safe_point(vm)?;
                }
            }
            _=>return Err(invalid("incomplete XML serializer plan").into()),
        }
        operation(vm,w,|vm|writer::end_element(vm,w,false))
    })();
    vm.transient_roots.truncate(mark);result
}
pub(super) fn document(vm:&mut Runtime,plan:&Plan,w:&Value,value:&Value)->VmResult<()>{
    if int(vm,w,STATE)?==0{operation(vm,w,|vm|writer::declaration(vm,w,None,true))?;}
    element(vm,plan,w,value,&plan.root,None,true,0)
}
