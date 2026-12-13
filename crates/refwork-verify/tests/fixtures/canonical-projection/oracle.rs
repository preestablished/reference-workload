use std::io::{self,Read};
use serde_json::{json,Value};
fn main(){
 let mut input=String::new();io::stdin().read_to_string(&mut input).unwrap();
 let cases:Vec<Value>=serde_json::from_str(&input).unwrap();
 let mut results=Vec::new();
 for c in cases{
    let artifact=c["yaml"].as_str().unwrap().as_bytes();
    let layout:Vec<_>=c["layout"].as_array().unwrap().iter().map(|r|scorer_features::ExtractRange{region:r["region"].as_str().unwrap().into(),layout_version:1,offset:r["offset"].as_u64().unwrap(),len:r["len"].as_u64().unwrap() as u32}).collect();
    let compiled=scorer_features::parse_feature_map(artifact).map_err(|e|format!("{e:?}")).and_then(|doc|scorer_features::compile(&doc,artifact,&layout,None).map(|r|r.0).map_err(|e|format!("{e:?}")));
    if c["valid"]==true && compiled.is_err(){eprintln!("{:?}",compiled.as_ref().err());}
    if let Ok(map)=compiled{
        assert!(c["valid"].as_bool().unwrap(),"unexpected oracle acceptance: {}",c["name"]);
        let wram:Vec<u8>=c["wram"].as_array().unwrap().iter().map(|v|v.as_u64().unwrap() as u8).collect();
        let mut packed=Vec::new();
        for r in &layout{packed.extend_from_slice(&wram[r.offset as usize..r.offset as usize+r.len as usize]);}
        let hash=scorer_novelty::canonical_hash(&map,&packed);
        results.push(json!({"name":c["name"],"layout":hex(&map.stable_layout_hash),"canonical":hex(&hash)}));
    }else{assert!(!c["valid"].as_bool().unwrap(),"oracle rejected {}",c["name"]);results.push(json!({"name":c["name"],"rejected":true}));}
 }
 println!("{}",serde_json::to_string_pretty(&results).unwrap());
}
fn hex(b:&[u8])->String{b.iter().map(|v|format!("{v:02x}")).collect()}
