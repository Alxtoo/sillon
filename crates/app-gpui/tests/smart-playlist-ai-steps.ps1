# Runs inside slice.ps1's owned GPUI process and synthetic profile.
function Ai-Rows {
 $raw=& python "$PSScriptRoot/p115e-data.py" $profile
 if($LASTEXITCODE -ne 0){throw 'Failed to read owned SQLite fixture'}
 return $raw|ConvertFrom-Json
}
function Ai-Review([string]$prompt,[string]$tag){
 Sm-Value 'Smart playlist prompt' $prompt
 Sm-Invoke 'Interpret'
 $null=Sm-Node 'Apply proposed rules' -Action
 $null=Sm-Node '*songs match*'
 if(Sm-Find 'Save smart playlist'){throw 'Save exposed in proposal review'}
 Sm-Capture $tag
 Capture $tag
}
function Ai-Refuse([string]$prompt,[int]$posts){
 Sm-Value 'Smart playlist prompt' $prompt
 Sm-Invoke 'Interpret'
 $null=Sm-Node '*cannot infer mood*'
 $attempts=if(Test-Path "$profile/mock-posts.txt"){@(Get-Content "$profile/mock-posts.txt").Count}else{0}
 if($attempts -ne $posts){throw 'Unsupported request reached the provider'}
}
function Ai-Value([string]$name){return (Sm-Node $name).GetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern).Current.Value}
$stored=(Ai-Rows).'Nested fixture'
Sm-Library;Sm-Invoke 'Nested fixture*';Sm-Invoke 'Edit'
if(Sm-Find 'Refine with AI'){throw 'Disabled provider visible'}
Sm-Value 'Limit songs' '12'
$null=Sm-Node '*songs match*'
Sm-Invoke 'Cancel smart playlist editing'
if((Ai-Rows).'Nested fixture'.raw -cne $stored.raw){throw 'Abandoned offline edit wrote the definition'}
Sm-Invoke 'Settings';Sm-Invoke 'Integrations';Sm-Invoke 'Enable AI for DJ and Smart Playlists'
Sm-Library;Sm-Invoke 'New smart playlist';Sm-Value 'Smart playlist name' 'Local fixture draft'
Sm-Invoke 'Generate with AI'
if(Test-Path "$profile/mock-receipts.jsonl"){throw 'Premature request'}
Ai-Refuse 'Liked tracks with no recent play.' 0
Ai-Refuse "Liked tracks that haven't been played recently." 0
Ai-Refuse 'Liked tracks with no listening history whose title contains "Synthetic track".' 0
Ai-Refuse 'Change the sort to recently played, oldest first.' 0
Ai-Refuse 'Sort by title, but set it to Z-A.' 0
Ai-Refuse 'Sort by title, and only include tracks with a duration.' 0
Ai-Refuse 'Create a playlist with an OR group for artists: "Alice", "Energy", and' 0
Ai-Refuse 'Create a playlist with an AND group for artists: "Alice", "Energy", and. Limit to 100.' 0
Ai-Refuse 'Liked tracks with zero listening activity whose title contains "Synthetic track".' 0
if((Sm-Find 'Apply proposed rules') -or (Ai-Rows).'Local fixture draft'){throw 'Unspecified history window reached review or changed SQLite'}
Ai-Refuse 'Find songs by artists known for high energy.' 0
Ai-Review 'Liked tracks that have not been played in the last 30 days, fewer than 3 skips, least played, limit 50.' 'create-review'
if((Ai-Value 'Limit songs') -ne '50'){throw 'Incorrect generated limit'}
Sm-Invoke 'Cancel AI proposal'
if((Ai-Value 'Smart playlist name') -ne 'Local fixture draft' -or (Ai-Value 'Limit songs') -ne ''){throw 'Cancel lost original draft'}
Sm-Invoke 'Generate with AI'
Sm-Value 'Smart playlist prompt' 'Liked songs by either "Synthetic artist 1" or "Missing Energy".'
Sm-Invoke 'Interpret'
$null=Sm-Node '*omitted a requested name*'
if(@(Get-Content "$profile/mock-posts.txt").Count -ne 2 -or (Sm-Find 'Apply proposed rules') -or (Ai-Rows).'Local fixture draft'){throw 'The omitted artist reached review or changed SQLite'}
Ai-Refuse 'Songs by "Synthetic artist 1" and BPM under 120.' 2
Sm-Value 'Smart playlist prompt' 'Songs by either "Synthetic artist 1" or "Energy".'
Sm-Invoke 'Interpret'
if(Sm-Find 'Apply proposed rules'){throw 'The provider excluded a qualifying collaboration and the editor offered Apply'}
$null=Sm-Node '*invalid rules*'
if(@(Get-Content "$profile/mock-posts.txt").Count -ne 3 -or (Sm-Find 'Apply proposed rules') -or (Ai-Rows).'Local fixture draft'){throw 'A reply excluding the collaboration reached review or changed SQLite'}
Ai-Review 'Create a playlist with an OR group for these two artists: "Synthetic artist 1" and "Energy". Only include liked tracks under 5 minutes.' 'nested-review'
$null=Sm-Node 'Match mode, Group 2,*'
Sm-Value 'Value, Condition 3 of 3 in group 1: Duration shorter than 5:00' '4:00'
Sm-Value 'Limit songs' '7'
$null=Sm-Node 'Proposed*Limit 7*Duration shorter than 4:00*'
Sm-Capture 'nested-edited';Capture 'nested-edited'
$null=Sm-Node '*Fixture track 61*'
$null=Sm-Node 'Apply proposed rules' -Action
Sm-Invoke 'Apply proposed rules'
if((Ai-Rows).'Local fixture draft'){throw 'Apply inserted a definition'}
Sm-Invoke 'Save smart playlist'
$null=Sm-Node 'Edit' -Action
$created=(Ai-Rows).'Local fixture draft'
if(!$created.id -or $created.rules.limit -ne 7 -or $created.rules.root.mode -ne 'all' -or
 $created.rules.root.items.Count -ne 3 -or $created.rules.root.items[0].value.kind -ne 'liked' -or
 $created.rules.root.items[1].value.mode -ne 'any' -or $created.rules.root.items[1].value.items.Count -ne 2 -or
 $created.rules.root.items[2].value.seconds -ne 240){throw 'Nested reviewed rules differ from saved row'}
$expectedCreated='{"version":1,"name":"Local fixture draft","root":{"mode":"all","items":[{"kind":"condition","value":{"kind":"liked","value":true}},{"kind":"group","value":{"mode":"any","items":[{"kind":"condition","value":{"kind":"artist","op":"is","text":"Synthetic artist 1"}},{"kind":"condition","value":{"kind":"artist","op":"is","text":"Energy"}}]}},{"kind":"condition","value":{"kind":"duration","op":"shorter_than","seconds":240}}]},"sort":"title_az","limit":7}'
if(($created.rules|ConvertTo-Json -Depth 30 -Compress) -cne $expectedCreated){throw 'Persisted Create differs from reviewed definition'}
Sm-Library;Sm-Invoke 'Nested fixture*';Sm-Invoke 'Edit'
Sm-Value 'Smart playlist name' 'Renamed locally'
Sm-Invoke 'Refine with AI'
Ai-Refuse 'Songs by "Synthetic artist 1" and BPM around 120.' 4
Sm-Value 'Smart playlist prompt' 'Set the playlist name to "High Energy". Keep the existing rules, sort, and limit. Do not change the sort to random.'
Sm-Invoke 'Interpret'
$null=Sm-Node 'Apply proposed rules' -Action
if((Ai-Value 'Smart playlist name') -cne 'High Energy' -or (Ai-Rows).'Nested fixture'.raw -cne $stored.raw){throw 'Rename review did not preserve the saved definition'}
Sm-Invoke 'Cancel AI proposal'
if((Ai-Value 'Smart playlist name') -cne 'Renamed locally'){throw 'Canceled rename lost the manual name'}
Sm-Invoke 'Refine with AI'
Ai-Review 'Limit to 100 and exclude tracks that are at least 5 minutes long.' 'duration-review'
$null=Sm-Node '*Duration shorter than 5:00*'
if((Ai-Value 'Limit songs') -ne '100' -or (Ai-Rows).'Nested fixture'.raw -cne $stored.raw){throw 'Duration and limit review differs from the requested draft-only change'}
Sm-Invoke 'Cancel AI proposal'
if((Ai-Value 'Limit songs') -ne '30' -or (Ai-Value 'Smart playlist name') -cne 'Renamed locally'){throw 'Cancel failed to restore metadata after duration review'}
Sm-Invoke 'Refine with AI'
Sm-Invoke 'Share up to 32*';Sm-Invoke 'Share current rule tree*'
Ai-Review 'Keep my conditions, add an OR group for these two artists: "Synthetic artist 1" and "Energy". Change the limit to 100. Do not exclude tracks that are at least 5 minutes long but were never played.' 'refine-review'
Sm-Value 'Limit songs' '9';$null=Sm-Node 'Proposed*Limit 9*';$null=Sm-Node 'Apply proposed rules' -Action
Sm-Invoke 'Apply proposed rules'
if((Ai-Rows).'Nested fixture'.raw -cne $stored.raw){throw 'Apply wrote an existing definition'}
Sm-Invoke 'Save smart playlist'
$null=Sm-Node 'Edit' -Action
$saved=(Ai-Rows).'Renamed locally'
if($saved.id -cne $stored.id -or $saved.rules.limit -ne 9 -or $saved.rules.sort -ne $stored.rules.sort -or
 ($saved.rules.root.items[0].value|ConvertTo-Json -Depth 24 -Compress) -cne ($stored.rules.root|ConvertTo-Json -Depth 24 -Compress) -or
 $saved.rules.root.items[1].value.mode -ne 'any'){throw 'Refined row or preserved subtree differs'}
$expectedRefine=[ordered]@{version=1;name='Renamed locally';root=[ordered]@{mode='all';items=@([ordered]@{kind='group';value=$stored.rules.root},$created.rules.root.items[1])};sort=$stored.rules.sort;limit=9}
if(($saved.rules|ConvertTo-Json -Depth 30 -Compress) -cne ($expectedRefine|ConvertTo-Json -Depth 30 -Compress)){throw 'Persisted Refine differs from reviewed definition'}
Sm-Invoke 'Edit'
if((Ai-Value 'Limit songs') -ne '9' -or (Ai-Value 'Smart playlist name') -ne 'Renamed locally'){throw 'Reopened different rules'}
$null=Sm-Node 'Match mode, Group 2,*'
if(@(Get-Content "$profile/mock-posts.txt").Count -ne 7){throw 'Unexpected number of provider requests'}
@{pass=$true;inferred_energy_refused=$true;bpm_threshold_refused=$true;bpm_target_refused=$true;omitted_artist_refused=$true;exclusive_or_refused=$true;collaboration_previewed=$true;rename_target_reviewed=$true;duration_and_limit_reviewed=$true;provider_attempts=7;offline_edit=$true;cancel_restored=$true;edited_nested_rule=$true;create_apply_without_insert=$true;refine_apply_without_update=$true;explicit_save=$true;reopened_same_id=$true;preserved_subtree=$true;no_playback=$true}|ConvertTo-Json|Set-Content "$profile/smart-playlist-result.json"
