import { mkdir, readFile, readdir, writeFile } from 'node:fs/promises';

const modules = [
  '@babel/runtime','@base-ui/react','@base-ui/utils','@floating-ui/core','@floating-ui/dom',
  '@tanstack/react-virtual','@tanstack/virtual-core','@floating-ui/react-dom','@floating-ui/utils','clsx','framer-motion','lucide-react',
  'motion-dom','motion-utils','react','react-dom','reselect','scheduler','tailwind-merge',
  'tailwindcss','use-sync-external-store',
];
const notices=[];
for(const name of modules) {
  const root=new URL(`./node_modules/${name}/`,import.meta.url);
  const pkg=JSON.parse(await readFile(new URL('package.json',root),'utf8'));
  const licenses=(await readdir(root)).filter(file=>/^licen[cs]e(?:\..*)?$/i.test(file));
  if(licenses.length===0) throw new Error(`License missing for ${name}`);
  for(const file of licenses) notices.push(`${name} ${pkg.version}\n\n${await readFile(new URL(file,root),'utf8')}`);
}
await mkdir(new URL('./dist/',import.meta.url),{recursive:true});
await writeFile(new URL('./dist/THIRD-PARTY-LICENSES.txt',import.meta.url),notices.join('\n\n'));
