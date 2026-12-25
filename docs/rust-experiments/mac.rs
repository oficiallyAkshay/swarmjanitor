use std::{collections::HashMap,ffi::CStr,mem,time::{Duration,Instant}};
fn report(l:&str){unsafe{
 let mut r:libc::rusage_info_v4=mem::zeroed();
 let rc=libc::proc_pid_rusage(libc::getpid(),libc::RUSAGE_INFO_V4,&mut r as *mut _ as *mut _);
 let mut tb=libc::mach_timebase_info{numer:0,denom:0};libc::mach_timebase_info(&mut tb);
 let cpu=(r.ri_user_time+r.ri_system_time) as f64*tb.numer as f64/tb.denom as f64/1e9;
 println!("{l}: rc={rc} footprint={:.2}MB peak={:.2}MB cpu={:.4}s",r.ri_phys_footprint as f64/1048576.0,r.ri_lifetime_max_phys_footprint as f64/1048576.0,cpu);}}
fn hash(b:&[u8])->u64{let mut h=0xcbf29ce484222325u64;for x in b{h^=*x as u64;h=h.wrapping_mul(0x100000001b3);}h}
fn owner(c:&mut HashMap<u32,String>,u:u32)->usize{c.entry(u).or_insert_with(||unsafe{let p=libc::getpwuid(u);if p.is_null(){u.to_string()}else{CStr::from_ptr((*p).pw_name).to_string_lossy().into_owned()}}).len()}
fn main(){
 let a:Vec<String>=std::env::args().collect();
 match a[1].as_str(){
 "sleep"=>{ // 1 s loop, N seconds
  let n:u64=a[2].parse().unwrap();for _ in 0..n{std::thread::sleep(Duration::from_secs(1));} report("sleep-loop");}
 "kq"=>{ // kevent with 1 s timeout; also EVFILT_VM registered
  let n:u64=a[2].parse().unwrap();unsafe{
  let kq=libc::kqueue();
  let mut ch:libc::kevent=mem::zeroed();ch.ident=0;ch.filter=libc::EVFILT_VM;ch.flags=libc::EV_ADD|libc::EV_ENABLE;ch.fflags=libc::NOTE_VM_PRESSURE;
  let mut out:libc::kevent=mem::zeroed();
  let ts=libc::timespec{tv_sec:1,tv_nsec:0};
  libc::kevent(kq,&ch,1,&mut out,1,&ts);
  let mut ev=0;let t=Instant::now();
  while t.elapsed().as_secs()<n{let r=libc::kevent(kq,std::ptr::null(),0,&mut out,1,&ts);if r>0{ev+=1;}}
  println!("pressure events {ev}");}
  report("kevent-1s");}
 "level"=>{unsafe{let mut v:i32=0;let mut l=4usize;
  let rc=libc::sysctlbyname(b"kern.memorystatus_vm_pressure_level\0".as_ptr() as _,&mut v as *mut _ as *mut _,&mut l,std::ptr::null_mut(),0);
  println!("level rc={rc} value={v}");} report("level");}
 "procs"=>{unsafe{ // libproc: list, uid, footprint, name
  let mut owners=HashMap::new();let mut tot=0u64;let mut cnt=0;
  for _ in 0..50{
  let nb=libc::proc_listpids(1u32,0,std::ptr::null_mut(),0);
  let mut pids=vec![0i32;nb as usize/4+16];
  let nb=libc::proc_listpids(1u32,0,pids.as_mut_ptr() as _,(pids.len()*4) as i32);
  cnt=0;tot=0;
  for &p in &pids[..nb as usize/4]{ if p==0{continue}
   let mut bi:libc::proc_bsdinfo=mem::zeroed();
   let r=libc::proc_pidinfo(p,libc::PROC_PIDTBSDINFO,0,&mut bi as *mut _ as *mut _,mem::size_of::<libc::proc_bsdinfo>() as i32);
   if r<=0{continue}
   let mut ru:libc::rusage_info_v4=mem::zeroed();
   if libc::proc_pid_rusage(p,libc::RUSAGE_INFO_V4,&mut ru as *mut _ as *mut _)==0{tot+=ru.ri_phys_footprint;}
   owner(&mut owners,bi.pbi_uid);cnt+=1;}}
  println!("procs {cnt} owners {} footprint sum {:.0}MB (50 passes)",owners.len(),tot as f64/1048576.0);} report("procs-libproc");}
 "procs400"=>{unsafe{ // a pass over the first 400 processes: sysctl list and owners, then footprint of each by proc_pid_rusage (a[3]="rusage"); a[2] = passes
  let passes:usize=a[2].parse().unwrap();let rus=a.get(3).map(|s|s=="rusage").unwrap_or(false);
  let mut owners=HashMap::new();let mut cnt=0;let mut tot=0u64;
  for _ in 0..passes{
  let mut mib=[libc::CTL_KERN,libc::KERN_PROC,libc::KERN_PROC_ALL,0];let mut sz=0usize;
  libc::sysctl(mib.as_mut_ptr(),3,std::ptr::null_mut(),&mut sz,std::ptr::null_mut(),0);
  let mut buf=vec![0u8;sz+sz/8];sz=buf.len();
  libc::sysctl(mib.as_mut_ptr(),3,buf.as_mut_ptr() as _,&mut sz,std::ptr::null_mut(),0);
  let n=(sz/648).min(400);cnt=n;tot=0;
  for i in 0..n{let u=*(buf.as_ptr().add(i*648+420) as *const u32);owner(&mut owners,u);
   if rus{let pid=*(buf.as_ptr().add(i*648+40) as *const i32);
    let mut ru:libc::rusage_info_v4=mem::zeroed();
    if libc::proc_pid_rusage(pid,libc::RUSAGE_INFO_V4,&mut ru as *mut _ as *mut _)==0{tot+=ru.ri_phys_footprint;}}}}
  println!("procs {cnt} owners {} footprint sum {:.0}MB ({passes} passes)",owners.len(),tot as f64/1048576.0);} report("procs400");}
 "procs-sysctl"=>{unsafe{
  let mut owners=HashMap::new();let mut cnt=0;
  for _ in 0..50{
  let mut mib=[libc::CTL_KERN,libc::KERN_PROC,libc::KERN_PROC_ALL,0];let mut sz=0usize;
  libc::sysctl(mib.as_mut_ptr(),3,std::ptr::null_mut(),&mut sz,std::ptr::null_mut(),0);
  let mut buf=vec![0u8;sz+sz/8];sz=buf.len();
  libc::sysctl(mib.as_mut_ptr(),3,buf.as_mut_ptr() as _,&mut sz,std::ptr::null_mut(),0);
  let n=sz/648;cnt=n;
  for i in 0..n{let u=*(buf.as_ptr().add(i*648+420) as *const u32);owner(&mut owners,u);}}
  println!("procs {cnt} owners {}",owners.len());} report("procs-sysctl");}
 "walk-std"=>{
  let mut cache:HashMap<u64,i64>=HashMap::new();let mut st=vec![std::path::PathBuf::from(&a[2])];
  use std::os::unix::{ffi::OsStrExt,fs::MetadataExt};
  while let Some(d)=st.pop(){let m=match std::fs::metadata(&d){Ok(m)=>m,Err(_)=>continue};cache.insert(hash(d.as_os_str().as_bytes()),m.mtime());
   if let Ok(rd)=std::fs::read_dir(&d){for e in rd.flatten(){if e.file_type().map(|t|t.is_dir()).unwrap_or(false){st.push(e.path());}}}}
  println!("folders {}",cache.len());report("walk-readdir");}
 "walk-bulk"=>{unsafe{
  let mut cache:HashMap<u64,i64>=HashMap::new();let mut st=vec![a[2].clone()];
  let mut buf=vec![0u8;32768];
  while let Some(d)=st.pop(){
   let c=std::ffi::CString::new(d.clone()).unwrap();
   let fd=libc::open(c.as_ptr(),libc::O_RDONLY|libc::O_DIRECTORY);if fd<0{continue}
   let mut st_:libc::stat=mem::zeroed();libc::fstat(fd,&mut st_);cache.insert(hash(d.as_bytes()),st_.st_mtime);
   let mut al:libc::attrlist=mem::zeroed();al.bitmapcount=5;al.commonattr=libc::ATTR_CMN_RETURNED_ATTRS|libc::ATTR_CMN_NAME|libc::ATTR_CMN_OBJTYPE;
   loop{let n=libc::getattrlistbulk(fd,&mut al as *mut _ as *mut _,buf.as_mut_ptr() as _,buf.len(),0);if n<=0{break}
    let mut p=0usize;for _ in 0..n{
     let len=*(buf.as_ptr().add(p) as *const u32) as usize;
     let mut q=p+4;q+=20; // returned attrs (attribute_set_t 20 bytes)
     let nref=*(buf.as_ptr().add(q) as *const i32) as usize; let noff=*(buf.as_ptr().add(q+4) as *const u32) as usize; // attrreference
     let name=CStr::from_ptr(buf.as_ptr().add(q+nref) as *const _).to_bytes();let _=noff;
     let ot=*(buf.as_ptr().add(q+8) as *const u32);
     if ot==2{let mut s=d.clone();s.push('/');s.push_str(&String::from_utf8_lossy(name));st.push(s);}
     p+=len;}}
   libc::close(fd);}
  println!("folders {}",cache.len());} report("walk-bulk");}

 "walk-compact"=>{unsafe{
  let mut tab=vec![0u64;65536];let mut st=vec![a[2].clone()];let mut cnt=0;
  let mut buf=vec![0u8;8192];
  while let Some(d)=st.pop(){
   let c=std::ffi::CString::new(d.clone()).unwrap();
   let fd=libc::open(c.as_ptr(),libc::O_RDONLY|libc::O_DIRECTORY);if fd<0{continue}
   let mut st_:libc::stat=mem::zeroed();libc::fstat(fd,&mut st_);
   let h=hash(d.as_bytes());let mut i=(h as usize)&65535;while tab[i]!=0{i=(i+1)&65535;}
   tab[i]=(h&0xffffffff00000000)|(st_.st_mtime as u64&0xffffffff)|1<<0;cnt+=1;
   let mut al:libc::attrlist=mem::zeroed();al.bitmapcount=5;al.commonattr=libc::ATTR_CMN_RETURNED_ATTRS|libc::ATTR_CMN_NAME|libc::ATTR_CMN_OBJTYPE;
   loop{let n=libc::getattrlistbulk(fd,&mut al as *mut _ as *mut _,buf.as_mut_ptr() as _,buf.len(),0);if n<=0{break}
    let mut p=0usize;for _ in 0..n{
     let len=*(buf.as_ptr().add(p) as *const u32) as usize;let q=p+24;
     let nref=*(buf.as_ptr().add(q) as *const i32) as usize;
     let name=CStr::from_ptr(buf.as_ptr().add(q+nref) as *const _).to_bytes();
     let ot=*(buf.as_ptr().add(q+8) as *const u32);
     if ot==2{let mut s=String::with_capacity(d.len()+1+name.len());s.push_str(&d);s.push('/');s.push_str(&String::from_utf8_lossy(name));st.push(s);}
     p+=len;}}
   libc::close(fd);}
  println!("folders {cnt}");} report("walk-compact");}

 "procs-passwd"=>{unsafe{
  let pw=std::fs::read_to_string("/etc/passwd").unwrap();
  let mut m:HashMap<u32,&str>=HashMap::new();
  for l in pw.lines(){if l.starts_with('#'){continue}let f:Vec<&str>=l.split(':').collect();if f.len()>2{if let Ok(u)=f[2].parse(){m.insert(u,f[0]);}}}
  let mut found=std::collections::HashSet::new();let mut cnt=0;
  for _ in 0..50{
  let mut mib=[libc::CTL_KERN,libc::KERN_PROC,libc::KERN_PROC_ALL,0];let mut sz=0usize;
  libc::sysctl(mib.as_mut_ptr(),3,std::ptr::null_mut(),&mut sz,std::ptr::null_mut(),0);
  let mut buf=vec![0u8;sz+sz/8];sz=buf.len();
  libc::sysctl(mib.as_mut_ptr(),3,buf.as_mut_ptr() as _,&mut sz,std::ptr::null_mut(),0);
  let n=sz/648;cnt=n;
  for i in 0..n{let u=*(buf.as_ptr().add(i*648+420) as *const u32);found.insert(m.get(&u).map(|s|s.len()).unwrap_or(0)+u as usize*1000);}}
  println!("procs {cnt} owners {} passwd entries {}",found.len(),m.len());} report("procs-sysctl-passwd");}
 _=>{}}
}
