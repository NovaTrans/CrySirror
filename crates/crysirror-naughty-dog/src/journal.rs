// SPDX-License-Identifier: MPL-2.0
//! ProcessJournal (BCAS20097): an independently skinned carried book. Native
//! 0x625408 requests leftHand→root; 0x466314 maps that target to the prop bone.
use crate::{anim,mesh,package::Directory,scene,skeleton};
use anyhow::{Context,Result,ensure};
use crysirror_asset::interchange::glb::{Document,Node};
use crysirror_core::service::AssetReader;
use glam::Mat4;

pub(crate) const SOCKET:&str="l_hand_prop_attachment";
pub(crate) const ART:&str="u2-journal-lod0";
pub(crate) struct Book {pub model:Document,pub hero:Document,pub opening:f32,pub closing:f32,pub left:f32,pub right:f32,pub draws:usize}

pub(crate) fn build(src:&dyn AssetReader,limit:u64,tex:u32,hero:&skeleton::Skeleton,ambient:Option<f32>)->Result<Book>{
    let package=mesh::Loaded::read(src,limit)?;
    let dir=Directory::read(src)?;
    let mut meshes=scene::meshes_of(&package,&dir)?;scene::place_art_group(&mut meshes);
    let sk=skeleton::of_package(&package)?.context("missing journal hierarchy")?;
    let mut clips=vec![];
    let mut lengths=[0.;5];
    for (i,wanted) in ["open","idle","page-close","page-turn-left","page-turn-right"].iter().enumerate(){
        let (name,at)=anim::items(&package).find(|(n,_)|n==wanted).with_context(||format!("journal missing {wanted}"))?;
        ensure!(anim::hierarchy(&package,at)?==sk.hash,"journal clip skeleton for {wanted}");
        clips.push(anim::decode(&package,at,name,sk.animated)?);lengths[i]=anim::duration(&package,at)?;
    }
    let mut hero_clips=vec![];
    for wanted in ["hero-read-journal","hero-read-journal-idle","hero-close","hero-page-turn-left","hero-page-turn-right"]{
        let (name,at)=anim::items(&package).find(|(n,_)|*n==wanted).context("missing original hero journal clip")?;
        ensure!(anim::hierarchy(&package,at)?==hero.hash,"hero journal clip skeleton mismatch");
        hero_clips.push(anim::decode(&package,at,name,hero.animated)?);
    }
    let mut model=scene::document_lit(ART,&meshes,src,&dir,tex,None,Some(&scene::Rig{skeleton:&sk,clips:&clips}))?;
    let draws=model.meshes.iter().map(|(_,p)|p.len()).sum();
    if let Some(scale)=ambient {
        for m in &mut model.materials{
            m.engine.as_mut().context("journal missing typed material")?.indirect_light_scale=scale;
        }
    }
    // Scene's rigid attach applies current_socket * inverse(rest_socket)
    // to independent root nodes. Pre-bind the book's root to that socket
    // (and do not let the follow-by-name operation replace its own root).
    let inv=|s:&skeleton::Skeleton,n:&str| ->Result<Mat4>{
        let i=s.names.iter().position(|x|x==n).with_context(||format!("missing journal socket {n}"))?;
        Ok(Mat4::from_cols_array(&s.inverse_bind[i]))
    };
    let pre=inv(hero,SOCKET)?.inverse()*inv(&sk,"root")?;
    for node in &mut model.nodes{node.name=format!("journal:{}",node.name);}
    let mut mount=Node::named("journal:mount");let(s,r,t)=pre.to_scale_rotation_translation();
    mount.translation=t.to_array();mount.rotation=r.to_array();mount.scale=s.to_array();
    mount.children=std::mem::take(&mut model.roots);model.roots.push(model.nodes.len());model.nodes.push(mount);
    Ok(Book{model,hero:scene::animation_library(&scene::Rig{skeleton:hero,clips:&hero_clips}),opening:lengths[0],closing:lengths[2],left:lengths[3],right:lengths[4],draws})
}
