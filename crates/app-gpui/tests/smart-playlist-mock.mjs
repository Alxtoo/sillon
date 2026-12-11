import http from 'node:http';
import fs from 'node:fs';
import path from 'node:path';
const profile = fs.realpathSync(process.argv[2]);
const root = fs.realpathSync(path.join(process.env.SILLON_NATIVE_ROOT, 'p11.5g', 'profiles'));
const rel = path.relative(root, profile);
if (!rel || rel.startsWith('..') || path.isAbsolute(rel)) throw Error('synthetic profile only');

const artists = {any:[{artist_is:'Synthetic artist 1'}, {artist_is:'Energy'}]};
const stories = new Map([
  ['Liked songs by either "Synthetic artist 1" or "Missing Energy".',
    ['omitted', [{require:{liked:true}}, {require:{artist_is:'Missing Energy'}}]]],
  ['Songs by either "Synthetic artist 1" or "Energy".',
    ['exclusive', [{require:artists}, {require:{any:[{artist_is_not:'Synthetic artist 1'},{artist_is_not:'Energy'}]}}]]],
  ['Set the playlist name to "High Energy". Keep the existing rules, sort, and limit. Do not change the sort to random.', ['rename', [{name:'High Energy'}]]],
  ['Limit to 100 and exclude tracks that are at least 5 minutes long.', ['duration', [{limit:100}, {require:{shorter_than_seconds:300}}]]],
  ['Liked tracks that have not been played in the last 30 days, fewer than 3 skips, least played, limit 50.',
    ['create', [{require:{liked:true}}, {require:{not_played_within_days:30}}, {require:{skips_at_most:2}}, {sort:'least_played'}, {limit:50}]]],
  ['Create a playlist with an OR group for these two artists: "Synthetic artist 1" and "Energy". Only include liked tracks under 5 minutes.',
    ['nested', [{require:{liked:true}}, {require:artists}, {require:{shorter_than_seconds:300}}]]],
  ['Keep my conditions, add an OR group for these two artists: "Synthetic artist 1" and "Energy". Change the limit to 100. Do not exclude tracks that are at least 5 minutes long but were never played.',
    ['refine', [{require:artists}, {limit:100}]]],
]);
const server = http.createServer((req,res)=>{
  if (req.url==='/shutdown') {res.end('bye');server.close();server.closeAllConnections();return;}
  if (req.method!=='POST' || req.url!=='/v1/chat/completions') {res.writeHead(404).end();return;}
  fs.appendFileSync(path.join(profile,'mock-posts.txt'),'POST\n');
  let body='';
  req.on('data', chunk=>{body+=chunk;if(body.length>65536)req.destroy();});
  req.on('end',()=>{
    try {
      const data=JSON.parse(body), messages=data.messages;
      const [story, edits]=stories.get(messages.at(-1).content);
      const consent=story==='refine';
      const context=consent ? JSON.parse(messages[1].content) : {};
      const valid=req.headers.authorization==='Bearer synthetic-p115c-only'
        && data.response_format?.json_schema?.name==='smart_playlist_edits_v1'
        && messages.length===(consent?3:2) && !body.includes('PLfixture')
        && !body.includes('p1100000000') && !body.includes('synthetic-p115c-only')
        && (!consent || (context.indexed_playlist_names?.[0]?.[1]==='Fixture playlist' && context.existing_rules?.group?.mode==='any'));
      fs.appendFileSync(path.join(profile,'mock-receipts.jsonl'),JSON.stringify({story,valid,optional_context:consent})+'\n');
      if(!valid){res.writeHead(400).end();return;}
      res.writeHead(200,{'Content-Type':'application/json'}).end(JSON.stringify({choices:[{message:{content:JSON.stringify({version:1,edits})}}]}));
    }catch{res.writeHead(400).end();}
  });
});
server.listen(0,'127.0.0.1',()=>fs.writeFileSync(path.join(profile,'mock-ready.json'),JSON.stringify({pid:process.pid,url:'http://127.0.0.1:'+server.address().port})));
