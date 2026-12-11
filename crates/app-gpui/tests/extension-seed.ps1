New-Item -ItemType Directory "$profile\config\extensions\audit-permissions" -Force | Out-Null
@'
id = 'audit-permissions'
name = 'Audit permissions'
version = '1'
api_version = 1
description = 'Audit capability disclosure'
node = 'never-run.mjs'
capabilities = ['events.track', 'events.playback', 'events.position', 'read.queue', 'commands.playback', 'commands.queue']
'@ | Set-Content "$profile\config\extensions\audit-permissions\extension.toml" -Encoding ASCII
@'
import {createInterface} from 'node:readline';
import {writeFileSync} from 'node:fs';
const input=createInterface({input:process.stdin});
input.on('line',line=>{
 const request=JSON.parse(line);
 if(request.method==='initialize'){
  writeFileSync(new URL('audit-started.txt',import.meta.url),'Initialized local audit fake.');
  process.stdout.write(JSON.stringify({jsonrpc:'2.0',id:request.id,result:{}})+'\n');
 }
});
input.on('close',()=>process.exit(0));
'@ | Set-Content "$profile\config\extensions\audit-permissions\never-run.mjs" -Encoding ASCII

if($ExtensionPersisted) {
 @'

[extensions.audit-permissions]
enabled = true
capabilities = ['events.track', 'events.playback', 'events.position', 'read.queue', 'commands.playback', 'commands.queue']
'@ | Add-Content "$profile\config\config.toml" -Encoding ASCII
}
