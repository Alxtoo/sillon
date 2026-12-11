# Dot-sourced by slice.ps1 before launch. Synthetic profile data only; ASCII only.
# Obscure three-modifier chords: nothing here can collide with a common desktop shortcut.
@'

[shortcuts]
global_enabled = false
global_actions = []
[shortcuts.bindings]
mini = 'Ctrl+Alt+Shift+F9'
mute = 'Ctrl+Alt+Shift+F8'
'@ | Add-Content "$profile\config\config.toml" -Encoding ASCII

function Seed-P115dExtensions {
 # A valid local fake (never downloaded, never third-party) and one with a broken manifest.
 New-Item -ItemType Directory "$profile\config\extensions\p115d-fake" -Force | Out-Null
 @'
id = 'p115d-fake'
name = 'P115d fake'
version = '1'
api_version = 1
description = 'Local synthetic extension'
node = 'fake.mjs'
capabilities = ['events.track', 'read.queue']
'@ | Set-Content "$profile\config\extensions\p115d-fake\extension.toml" -Encoding ASCII
 @'
import {createInterface} from 'node:readline';
import {writeFileSync} from 'node:fs';
const input=createInterface({input:process.stdin});
input.on('line',line=>{
 const request=JSON.parse(line);
 if(request.method==='initialize'){
  writeFileSync(new URL('started.txt',import.meta.url),'Initialized local P11.5d fake.');
  process.stdout.write(JSON.stringify({jsonrpc:'2.0',id:request.id,result:{}})+'\n');
 }
});
input.on('close',()=>process.exit(0));
'@ | Set-Content "$profile\config\extensions\p115d-fake\fake.mjs" -Encoding ASCII
 New-Item -ItemType Directory "$profile\config\extensions\p115d-broken" -Force | Out-Null
 "id = 'p115d-broken'`nname = 'P115d broken'" | Set-Content "$profile\config\extensions\p115d-broken\extension.toml" -Encoding ASCII
}

if($P115dSeed) {
 # Gallery state shared by both frontends: a rebound row, an unbound row, an ineligible
 # global row, a user preset and the two synthetic extensions.
 $config=Get-Content "$profile\config\config.toml" -Raw
 $config=$config.Replace("global_enabled = false`r`nglobal_actions = []","global_enabled = true`r`nglobal_actions = ['mini', 'next']").Replace("global_enabled = false`nglobal_actions = []","global_enabled = true`nglobal_actions = ['mini', 'next']")
 $config=$config.Replace("mute = 'Ctrl+Alt+Shift+F8'","mute = 'Ctrl+Alt+Shift+F8'`nnext = 'F6'`nprevious = ''")
 $config+=@'

[audio_studio]
enabled = false
preamp = -1.5
bands = [2.0, 1.0, 0.0, -1.0, -2.0, -1.0, 0.0, 1.0, 2.0, 3.0]
prevent_clipping = true
selected_preset = 'P115d preset'
[[audio_studio.user_presets]]
name = 'P115d preset'
preamp = -1.5
bands = [2.0, 1.0, 0.0, -1.0, -2.0, -1.0, 0.0, 1.0, 2.0, 3.0]
'@
 $config | Set-Content "$profile\config\config.toml" -Encoding ASCII
 Seed-P115dExtensions
}
