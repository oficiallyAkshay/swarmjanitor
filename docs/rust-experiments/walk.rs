// Walk a folder tree on one thread, keep a cache of (path hash -> mtime) per folder, report counts.
use std::{collections::HashMap,fs,path::PathBuf,hash::{Hash,Hasher},collections::hash_map::DefaultHasher,os::unix::fs::MetadataExt};
fn h(p:&std::path::Path)->u64{let mut s=DefaultHasher::new();p.hash(&mut s);s.finish()}
fn main(){
 let root=PathBuf::from(std::env::args().nth(1).unwrap());
 let mode=std::env::args().nth(2).unwrap_or("hash".into());
 let mut cache:HashMap<u64,i64>=HashMap::new();
 let mut stack=vec![root]; let mut n=0u64;
 while let Some(d)=stack.pop(){
  let m=match fs::metadata(&d){Ok(m)=>m,Err(_)=>continue};
  if mode=="hash"{cache.insert(h(&d),m.mtime());} else {cache.insert(n,m.mtime());}
  n+=1;
  if let Ok(rd)=fs::read_dir(&d){ for e in rd.flatten(){ if e.file_type().map(|t|t.is_dir()).unwrap_or(false){stack.push(e.path());} } }
 }
 println!("folders {} cached {}",n,cache.len());
}
