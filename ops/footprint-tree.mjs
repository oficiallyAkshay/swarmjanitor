// Builds the tree and the cache.json the footprint trial of docs/rust.md reads: node ops/footprint-tree.mjs <tree root> <repository count, a multiple of 50> <cache.json to write>.
import fs from 'node:fs';
const [,, root, repos, out] = process.argv;
const n = +repos; const per = n/50;
const V = {};
for (let g=0; g<50; g++) for (let i=0;i<per;i++){
  const d=`${root}/g${g}/r${i}`; fs.mkdirSync(`${d}/.git`,{recursive:true});
  (V[`${root}/g${g}`] ??= {})[`r${i}`] = {keep:'keep-me',print:'0123456789abcdef',until:5};
}
const gone=[];
for (let k=0;k<90000-n;k++) gone.push([`/gone/d${k%900}`,`n${k}`]);
const all=[]; for (const [d,m] of Object.entries(V)) for (const [nm,v] of Object.entries(m)) all.push([d,nm,v]);
for (const [d,nm] of gone) all.push([d,nm,{keep:'keep-me',print:'0123456789abcdef',until:5}]);
let s=JSON.stringify({format:4,seen:{x:1}});
for (let i=0;i<all.length;i+=1000){const o={};for(const [d,nm,v] of all.slice(i,i+1000))(o[d]??={})[nm]=v;s+='\n'+JSON.stringify(o);}
fs.writeFileSync(out,s);
