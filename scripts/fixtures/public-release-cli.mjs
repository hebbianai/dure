import { execFileSync, spawnSync } from "node:child_process";
import { createHash, generateKeyPairSync, sign } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { withoutLocalGitOverrides } from "../lib/git-environment.mjs";
import { assembleReleaseFiles } from "../lib/public-release-contract.mjs";
import { debWithHostTools } from "./host-tools-deb.mjs";
import {
  RELEASE_CARGO_INVENTORY_PATH,
  RELEASE_CARGO_WORKSPACES,
  prepareReleaseCandidate,
  replaceReleaseCargoLock,
} from "../lib/release-candidate.mjs";

// Jobs of a full public-repository.yml run. The frontend and script suites
// run as matrix jobs whose names carry a shard or test group suffix.
export const PUBLIC_CI_JOB_NAMES = Object.freeze([
  "Select public checks",
  "Documentation checks",
  "Frontend checks (shard 1)",
  "Frontend checks (shard 2)",
  "Frontend checks (shard 3)",
  "Script checks (vitest)",
  "Script checks (frontend authority)",
  "Script checks (launch and processes)",
  "Script checks (deadlines)",
  "Mobile web checks",
  "Shared protocol (ubuntu-24.04)",
  "Hmux checks",
  "App core checks",
  "Desktop checks",
  "Relay checks",
  "Public repository checks",
]);

const fakeGh = String.raw`#!/usr/bin/env node
const fs=require('node:fs'),path=require('node:path'),crypto=require('node:crypto');
const argv=process.argv.slice(2), stateFile=process.env.RELEASE_TEST_STATE;
let state=JSON.parse(fs.readFileSync(stateFile));
const save=()=>fs.writeFileSync(stateFile,JSON.stringify(state));
const answer=value=>{save();console.log(JSON.stringify(value));};
const fail=(status,message='fixture API refusal')=>{save();console.log(JSON.stringify({status:String(status),message}));console.error('HTTP '+status);process.exit(1);};
fs.appendFileSync(process.env.RELEASE_TEST_CALLS,JSON.stringify(argv)+'\n');
if(process.env.RELEASE_TAG_KEY)fs.appendFileSync(process.env.RELEASE_TEST_LEAKS,JSON.stringify(['gh',...argv.slice(0,2)])+'\n');
const arg=name=>argv[argv.indexOf(name)+1];
// Takes the request, writes a part and then sends nothing more.
const stall=key=>{if(!(state.stalledDownloads?.[key]>0))return;state.stalledDownloads[key]--;fs.writeFileSync(path.join(arg('--dir'),'partial-download'),'');save();Atomics.wait(new Int32Array(new SharedArrayBuffer(4)),0,0,20000);console.error('the stalled download was never ended');process.exit(9);};
const timeout=key=>{stall(key);if(!(state.flakyDownloads?.[key]>0))return;state.flakyDownloads[key]--;fs.writeFileSync(path.join(arg('--dir'),'partial-download'),'');save();console.error('read tcp 10.0.0.2:50000->140.82.112.6:443: read: operation timed out');process.exit(1);};
const sha=bytes=>crypto.createHash('sha1').update('blob '+bytes.length+'\0').update(bytes).digest('hex');
const previous=(bytes,channel='beta')=>({type:'file',path:channel+'/latest.json',encoding:'base64',sha:sha(bytes),content:bytes.toString('base64')});
// Public CI: one completed run per commit unless state.ciRuns lists several.
// Run ids are registered on listing and stay clear of the release run id.
const ciJobNames=${JSON.stringify(PUBLIC_CI_JOB_NAMES)};
const ciRuns=commit=>(state.ciRuns?.[commit]??[{}]).map((run,index)=>{
  const key=commit+'/'+index;
  state.ciRunIds??={};
  state.ciRunIds[key]??=1000+Object.keys(state.ciRunIds).length;
  return {id:state.ciRunIds[key],event:run.event??'push',headBranch:run.headBranch??'main',conclusion:run.conclusion??state.ciConclusions?.[commit]??state.ciConclusion??'success',jobs:{...state.ciJobs,...run.jobs}};
});
if(argv[0]==='api'){
  const route=argv[1];
  // Exact answers a test sets for a route; a number is an HTTP refusal.
  if(state.routes&&Object.hasOwn(state.routes,route)){const value=state.routes[route];if(typeof value==='number')fail(value);answer(value);process.exit(0);}
  if(route==='user'){
    answer({login:state.operator??'release-admin'});
  }else if(route.includes('/compare/')){
    answer({base_commit:{sha:route.split('/compare/')[1].split('...')[0]},status:state.toolingComparison??'identical'});
  }else if(route.includes('/collaborators/')){
    answer({permission:state.permissions?.[route.split('/').at(-2)]??'admin'});
  }else if(route.includes('/commits/')){
    const ref=decodeURIComponent(route.split('/commits/')[1]);
    const sha=state.refs?.[ref];
    if(!sha)fail(404);else answer({sha});
  }else if(route.includes('/contents/stable/latest.json')){
    // The Stable feed, absent until a first promotion writes it.
    if(argv.includes('--method')){
      const input=JSON.parse(fs.readFileSync(0,'utf8'));
      if(input.sha!==state.stablePrevious?.sha)fail(409);
      state.stablePrevious=previous(Buffer.from(input.content,'base64'),'stable');
      answer({content:{sha:state.stablePrevious.sha}});
    }else if(state.stablePrevious)answer(state.stablePrevious);else fail(404);
  }else if(route.startsWith('repos/hebbianai/dure/issues?')){
    answer(state.stableBlockers??[]);
  }else if(route.includes('/contents/beta/latest.json')){
    if(argv.includes('--method')){
      const input=JSON.parse(fs.readFileSync(0,'utf8'));
      if(state.metadataConflict){state.previous=previous(Buffer.from(JSON.stringify({...JSON.parse(Buffer.from(state.previous.content,'base64')),version:'0.2.30',platforms:{'darwin-aarch64':{signature:'other',url:'https://github.com/hebbianai/dure/releases/download/v0.2.30/Dure.app.tar.gz'}}})));fail(409);}
      if(input.sha!==state.previous?.sha)fail(409);
      state.previous=previous(Buffer.from(input.content,'base64'));
      state.staleMetadataReads=state.staleReadsAfterPut;
      if(state.lostMetadataResponse)fail(500,'response lost after commit');
      answer({content:{sha:state.previous.sha}});
    }else if(state.staleMetadataReads===true||state.staleMetadataReads>0){
      if(typeof state.staleMetadataReads==='number')state.staleMetadataReads--;
      answer(state.originalPrevious);
    }else if(state.previous)answer(state.previous);else fail(404);
  }else if(route.includes('/releases/tags/')){
    if(state.releaseReadError)fail(state.releaseReadError);
    if(state.draftByTagMissing&&state.release?.draft)fail(404);
    if(route.startsWith('repos/hebbianai/dure/')&&state.release)answer(state.release);else fail(404);
  }else if(route.startsWith('repos/hebbianai/dure/releases?')){
    if(state.releaseListError)fail(state.releaseListError);
    const page=Number(new URL('https://fixture/'+route).searchParams.get('page'));
    if(state.release&&state.hiddenListings>0){state.hiddenListings--;answer([]);}
    else answer(state.releasePages?.[page-1]??[...(state.release?[state.release]:[]),...(state.extraReleases??[])]);
  }else if(/^repos\/hebbianai\/dure\/releases\/\d+$/.test(route)){
    if(state.releaseDetailError)fail(state.releaseDetailError);
    if(Number(route.split('/').at(-1))!==state.release?.id)fail(404);
    answer(state.releaseDetail??state.release);
  }else if(route.endsWith('/git/matching-refs/tags/v')){
    answer(state.tagRefs??[]);
  }else if(route.includes('/git/ref/')){
    if(route.startsWith('repos/hebbianai/dure/')&&state.hasRemoteTag)answer({object:{type:'commit',sha:state.tagSha}});else fail(404);
  }else if(/\/actions\/runs\/\d+\/artifacts\?name=release-selection$/.test(route)){
    // Every run lists its record unless a test says otherwise.
    answer({total_count:1,artifacts:[{name:'release-selection',expired:false}]});
  }else if(route.includes('/actions/runs/')&&route.includes('/jobs?')){
    const runId=Number(route.split('/actions/runs/')[1].split('/')[0]);
    const ciKey=Object.keys(state.ciRunIds??{}).find(key=>state.ciRunIds[key]===runId);
    if(ciKey){
      const [commit,index]=ciKey.split('/'),run=ciRuns(commit)[Number(index)];
      answer({total_count:ciJobNames.length,jobs:ciJobNames.map(name=>({name,status:'completed',conclusion:run.jobs[name]??'success'}))});
    }else{
      const verification=state.actualVerification??'success',preflight=verification==='success'?'skipped':'success';
      const linuxJobs=['linux-packages / Hmux for Linux','linux-packages / Linux package (x86_64)','linux-packages / Linux package (aarch64)','linux-sign'];
      const parallelMacos=state.parallelMacos===false?[]:['macos-hmux','macos-backend'];
      const names=['source','candidate','verification','host-preflight','version',...parallelMacos,'build',...linuxJobs,'draft','queue-wait'];
      const linuxConclusion=state.linuxOriginal?'success':'skipped';
      answer({total_count:names.length,jobs:names.map(name=>({name,conclusion:state.jobConclusions?.[name]??(name==='verification'?verification:name==='host-preflight'?preflight:linuxJobs.includes(name)?linuxConclusion:'success')}))});
    }
  }else if(route.includes('/actions/runs/')){
    answer({repository:{full_name:'hebbianai/dure'},path:'.github/workflows/release.yml',event:'workflow_dispatch',head_branch:state.headBranch??'main',head_sha:state.workflowSha??state.sourceSha,status:'completed',conclusion:state.runConclusion??'success'});
  }else fail(400,'unmodeled API '+route);
}else if(argv[0]==='run'&&argv[1]==='list'){
  if(arg('--workflow')!=='public-repository.yml')fail(404,'wrong workflow');
  const commit=arg('--commit');
  // Like gh, only the fields that were asked for.
  const fields=arg('--json').split(',');
  answer(ciRuns(commit).map(run=>({databaseId:run.id,headSha:commit,event:run.event,headBranch:run.headBranch,status:'completed',conclusion:run.conclusion})).map(run=>Object.fromEntries(fields.map(field=>[field,run[field]]))));
}else if(argv[0]==='run'&&argv[1]==='download'){
  timeout(arg('--name'));
  if(state.expiredArtifacts){save();console.error('no valid artifacts found to download');process.exit(1);}
  if(arg('--name')==='release-selection'){
    // Changes the draft while a promotion is still checking, as another writer could.
    if(state.afterSelection){Object.assign(state,state.afterSelection);delete state.afterSelection;save();}
    fs.writeFileSync(path.join(arg('--dir'),'selection.json'),JSON.stringify(state.selections?.[argv[2]]??state.selection??{schemaVersion:1,runId:'239',sourceRef:'main',workflowSha:state.workflowSha??state.sourceSha,sourceSha:state.sourceSha,tag:'v0.2.29',verification:'full'}));
  }else{
    const source=arg('--name').startsWith('release-linux-assets-')?state.linuxOriginal:state.original;
    for(const name of fs.readdirSync(source))fs.copyFileSync(path.join(source,name),path.join(arg('--dir'),name));
  }
}else if(argv[0]==='release'&&argv[1]==='create'){
  if(state.release)fail(422);
  state.release={id:91,tag_name:argv[2],body:arg('--notes'),draft:true,prerelease:true,assets:[]};
  if(state.lostCreateResponse)fail(500,'response lost after creation');
  answer(state.release);
}else if(argv[0]==='release'&&argv[1]==='upload'){
  const file=argv.at(-1),name=path.basename(file),bytes=fs.readFileSync(file);
  if(argv.includes('--clobber'))fail(400,'clobber forbidden');
  if(state.release.assets.some(asset=>asset.name===name))fail(422);
  if(state.failedUpload===name)fail(500,'upload not accepted');
  const asset={id:state.nextAssetId++,name,size:bytes.length,digest:'sha256:'+crypto.createHash('sha256').update(bytes).digest('hex'),state:'uploaded'};
  state.release.assets.push(asset);
  if(state.lostUpload===name)fail(500,'response lost after upload');
  answer(asset);
}else if(argv[0]==='release'&&argv[1]==='download'){
  timeout('release-download');
  for(const asset of state.release.assets){
    const dest=path.join(arg('--dir'),asset.name);
    fs.copyFileSync(path.join(state.published??state.original,asset.name),dest);
    if(state.tamperDownload&&asset.name==='Dure.app.tar.gz')fs.appendFileSync(dest,'changed');
  }
}else if(argv[0]==='release'&&argv[1]==='edit'){
  if(argv.includes('--notes-file')){
    state.release.body=fs.readFileSync(arg('--notes-file'),'utf8');
    if(state.lostNotesResponse)fail(500,'response lost after notes update');
  }else{
    if(!argv.includes('--draft=false')||!argv.includes('--latest=false')||!argv.includes('--prerelease'))fail(400);
    if(!state.publishStillDraft){state.release.draft=false;state.release.published_at=state.publishedAt??new Date().toISOString();}
    if(state.lostPublishResponse)fail(500,'response lost after publish');
  }
  answer(state.release);
}else fail(400,'unmodeled gh '+argv.join(' '));
`;

const fakeCurl = String.raw`#!/usr/bin/env node
const fs=require('node:fs'),path=require('node:path');
const argv=process.argv.slice(2),state=JSON.parse(fs.readFileSync(process.env.RELEASE_TEST_STATE));
fs.appendFileSync(process.env.RELEASE_TEST_CURL,JSON.stringify(argv)+'\n');
if(argv[0]!=='--disable'||argv.some(arg=>/authorization/i.test(arg)))process.exit(2);
const output=argv.includes('--output')?argv[argv.indexOf('--output')+1]:null,key=output?path.basename(argv.at(-1)):'feed';
if(state.stalledDownloads?.[key]>0){
  state.stalledDownloads[key]--;fs.writeFileSync(process.env.RELEASE_TEST_STATE,JSON.stringify(state));
  if(output)fs.writeFileSync(output,'partial');
  Atomics.wait(new Int32Array(new SharedArrayBuffer(4)),0,0,20000);console.error('the stalled download was never ended');process.exit(9);
}
if(state.flakyDownloads?.[key]>0){
  state.flakyDownloads[key]--;fs.writeFileSync(process.env.RELEASE_TEST_STATE,JSON.stringify(state));
  if(output)fs.writeFileSync(output,'partial');
  console.error('curl: (28) Operation timed out after 30000 milliseconds with 0 bytes received');process.exit(28);
}
if(output)fs.copyFileSync(path.join(state.published??state.original,key),output);
else if(argv.at(-1).includes('/stable/')){
  // A missing feed, or one the raw cache still reads as missing for stableCached404 more reads.
  if(!state.stablePrevious||state.stableCached404>0){
    if(state.stableCached404>0){state.stableCached404--;fs.writeFileSync(process.env.RELEASE_TEST_STATE,JSON.stringify(state));}
    console.error('curl: (22) The requested URL returned error: 404');process.exit(22);
  }
  process.stdout.write(Buffer.from(state.stablePrevious.content,'base64'));
}
else{
  // true keeps the raw cache stale; a number goes stale for that many reads.
  const stale=state.staleReadback===true||state.staleReadback>0;
  if(typeof state.staleReadback==='number'&&stale){state.staleReadback--;fs.writeFileSync(process.env.RELEASE_TEST_STATE,JSON.stringify(state));}
  process.stdout.write(Buffer.from((stale?state.originalPrevious:state.previous).content,'base64'));
}
`;

// Both of the repository's URLs reach the fixture's bare remote.
const remotes = [
  "https://github.com/hebbianai/dure.git",
  "git@github.com:hebbianai/dure.git",
];

// A release command calls git about forty times, and starting Node for each took
// most of the tests' time. Only what a test reads back goes through the recorder:
// a push, and any call that received the tag deploy key.
const fakeGit = `#!/bin/sh
record=$RELEASE_TAG_KEY
for arg do [ "$arg" != push ] || record=push; done
[ -z "$record" ] || exec "$(dirname "$0")/record-git" "$@"
for arg do
  shift
  case "$arg" in ${remotes.join("|")}) arg=$RELEASE_TEST_BARE ;; esac
  set -- "$@" "$arg"
done
exec /usr/bin/git "$@"
`;

const recordGit = `#!/usr/bin/env node
const cp=require('node:child_process');
const fs=require('node:fs');
// A push records which credential it carried, and whether the deploy key was on
// disk then.
const remotes=${JSON.stringify(remotes)};
const given=process.argv.slice(2);
// Records any git child that received the tag deploy key in its environment.
if(process.env.RELEASE_TAG_KEY)fs.appendFileSync(process.env.RELEASE_TEST_LEAKS,JSON.stringify(['git',...given.slice(0,2)])+'\\n');
if(given.includes('push')&&process.env.RELEASE_TEST_PUSH_REFUSAL){process.stderr.write(process.env.RELEASE_TEST_PUSH_REFUSAL+'\\n');process.exit(1);}
if(given.includes('push')&&process.env.RELEASE_TEST_PUSHES){
  const identity=(process.env.GIT_SSH_COMMAND??'').match(/-i '([^']+)'/)?.[1]??null;
  fs.appendFileSync(process.env.RELEASE_TEST_PUSHES,JSON.stringify({target:given.find(arg=>remotes.includes(arg))??null,identity,keyOnDisk:identity!==null&&fs.existsSync(identity),token:Boolean(process.env.GIT_CONFIG_VALUE_0)})+'\\n');
}
const argv=given.map(arg=>remotes.includes(arg)?process.env.RELEASE_TEST_BARE:arg);
const result=cp.spawnSync('/usr/bin/git',argv,{env:process.env,stdio:'inherit'});
process.exit(result.status??1);
`;

export const LINUX_FIXTURE_PACKAGES = Object.freeze([
  "Dure_0.2.29_aarch64.AppImage",
  "Dure_0.2.29_amd64.AppImage",
  "Dure_0.2.29_amd64.deb",
  "Dure_0.2.29_arm64.deb",
  "Dure_backend_0.2.29_linux_aarch64.tar.gz",
  "Dure_backend_0.2.29_linux_x86_64.tar.gz",
]);

/** `linux` adds a signed Linux package artifact; the release then serves the
 * assembled macOS and Linux set, as the draft job stages it. `capabilities` is
 * how many capabilities the source's control plane advertises. */
export function createPublicReleaseFixture({
  remoteVersion = true, linux = false, capabilities = 1, earlierTag, earlierMessage = "earlier source", sourceTitle = "source",
} = {}) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-release-cli-"));
  const repo = path.join(root, "repo"),
    bin = path.join(root, "bin"),
    original = path.join(root, "original"),
    bare = path.join(root, "remote.git"),
    temporary = path.join(root, "temporary");
  for (const directory of [repo, bin, original, temporary])
    fs.mkdirSync(directory);
  const env = withoutLocalGitOverrides();
  const git = (...argv) =>
    execFileSync("/usr/bin/git", argv, {
      cwd: repo,
      env,
      encoding: "utf8",
      stdio: ["ignore", "pipe", "pipe"],
    }).trim();
  const write = (file, body) => {
    fs.mkdirSync(path.dirname(path.join(repo, file)), { recursive: true });
    fs.writeFileSync(path.join(repo, file), body);
  };
  const { publicKey, privateKey } = generateKeyPairSync("ed25519");
  const id = Buffer.from("1122334455667788", "hex");
  const key = Buffer.from(
    `untrusted comment: fixture\n${Buffer.concat([Buffer.from("Ed"), id, publicKey.export({ format: "der", type: "spki" }).subarray(-32)]).toString("base64")}\n`,
  ).toString("base64");
  write("package.json", '{"version":"0.2.28"}\n');
  write("cli/package.json", '{"version":"0.2.28"}\n');
  write(
    "src-tauri/tauri.conf.json",
    JSON.stringify({
      version: "0.2.28",
      plugins: { updater: { pubkey: key } },
    }),
  );
  write(
    "src-tauri/Cargo.toml",
    '[package]\nname = "dure"\nversion = "0.2.28"\n',
  );
  write("hmux/Cargo.toml", '[workspace.package]\nversion = "0.2.28"\n');
  write(
    "cli/lib/control-plane-build-identity.json",
    JSON.stringify({
      identity: { capabilities: Array.from({ length: capabilities }, (_, index) => `fixture.c${index}.v1`) },
    }),
  );
  write(RELEASE_CARGO_INVENTORY_PATH, JSON.stringify(RELEASE_CARGO_WORKSPACES));
  for (const workspace of RELEASE_CARGO_WORKSPACES)
    write(
      workspace.lockPath,
      workspace.versionedPackages
        .map((name) => `[[package]]\nname = "${name}"\nversion = "0.2.28"\n\n`)
        .join(""),
    );
  git("init", "--initial-branch=main");
  git("config", "core.hooksPath", "/dev/null");
  git("config", "user.name", "Release fixture");
  git("config", "user.email", "release@example.test");
  if (earlierTag) {
    git("-c", "commit.gpgsign=false", "commit", "--allow-empty", "-m", earlierMessage);
    git("tag", earlierTag);
  }
  git("add", ".");
  git("-c", "commit.gpgsign=false", "commit", "-m", sourceTitle);
  const sourceSha = git("rev-parse", "HEAD");
  git("clone", "--bare", repo, bare);
  git("remote", "add", "origin", bare);
  const candidate = path.join(root, "candidate");
  const updateLocks = (directory, current, next) => {
    for (const workspace of RELEASE_CARGO_WORKSPACES) {
      const file = path.join(directory, workspace.lockPath);
      fs.writeFileSync(
        file,
        replaceReleaseCargoLock(
          fs.readFileSync(file, "utf8"),
          workspace,
          current,
          next,
        ),
      );
    }
  };
  prepareReleaseCandidate({
    root: repo,
    baseSha: sourceSha,
    bumpKind: "patch",
    outputDirectory: candidate,
    updateLocks,
  });
  git("add", ".");
  git("-c", "commit.gpgsign=false", "commit", "-m", "release: v0.2.29");
  const tagSha = git("rev-parse", "HEAD");
  if (remoteVersion) {
    git("tag", "v0.2.29");
    git(
      "push",
      "origin",
      "HEAD:refs/heads/release/v0.2.29",
      "refs/tags/v0.2.29",
    );
  } else git("switch", "--detach", sourceSha);
  const archive = Buffer.from(
    "signed test payload, not a real native application",
  );
  const signFile = (bytes, name) => {
    const signed = sign(
      null,
      createHash("blake2b512").update(bytes).digest(),
      privateKey,
    );
    const comment = `timestamp:1\tfile:${name}`;
    return Buffer.from(
      `untrusted comment: fixture\n${Buffer.concat([Buffer.from("ED"), id, signed]).toString("base64")}\ntrusted comment: ${comment}\n${sign(null, Buffer.concat([signed, Buffer.from(comment)]), privateKey).toString("base64")}\n`,
    ).toString("base64");
  };
  const signature = signFile(archive, "Dure.app.tar.gz");
  const manifest = {
    channel: "beta",
    version: "0.2.29",
    pub_date: "2026-09-18T00:00:00Z",
    platforms: {
      "darwin-aarch64": {
        signature,
        url: "https://github.com/hebbianai/dure/releases/download/v0.2.29/Dure.app.tar.gz",
      },
    },
  };
  fs.writeFileSync(path.join(original, "Dure.app.tar.gz"), archive);
  fs.writeFileSync(path.join(original, "Dure.app.tar.gz.sig"), signature);
  fs.writeFileSync(
    path.join(original, "Dure_0.2.29_aarch64.dmg"),
    "image fixture",
  );
  fs.writeFileSync(
    path.join(original, "latest.json"),
    JSON.stringify(manifest),
  );
  const prior = Buffer.from(
    JSON.stringify(manifest)
      .replaceAll("0.2.29", "0.2.27")
      .replaceAll("/dure/", "/hebbian-releases/"),
  );
  const previous = {
    type: "file",
    path: "beta/latest.json",
    encoding: "base64",
    content: prior.toString("base64"),
    sha: createHash("sha1")
      .update(`blob ${prior.length}\0`)
      .update(prior)
      .digest("hex"),
  };
  let linuxOriginal, published;
  if (linux) {
    linuxOriginal = path.join(root, "original-linux");
    fs.mkdirSync(linuxOriginal);
    for (const name of LINUX_FIXTURE_PACKAGES) {
      const text = `${name}: signed test payload, not a native package`;
      let bytes = Buffer.from(text);
      if (name.endsWith(".deb")) {
        // The checks read the installed files, of which this one has no lists.
        const work = path.join(root, "deb", name);
        fs.mkdirSync(path.join(work, "usr"), { recursive: true });
        fs.writeFileSync(path.join(work, "usr", "payload"), text);
        bytes = debWithHostTools(work, {});
      }
      fs.writeFileSync(path.join(linuxOriginal, name), bytes);
      fs.writeFileSync(path.join(linuxOriginal, `${name}.sig`), signFile(bytes, name));
    }
    published = assembleReleaseFiles({
      tag: "v0.2.29",
      macos: original,
      linux: linuxOriginal,
      output: path.join(root, "published"),
    });
  }
  const statePath = path.join(root, "state.json"),
    calls = path.join(root, "calls.jsonl");
  const initial = {
    linuxOriginal,
    published,
    sourceSha,
    tagSha,
    original,
    nextAssetId: 100,
    release: null,
    hasRemoteTag: remoteVersion,
    previous,
    originalPrevious: previous,
  };
  fs.writeFileSync(statePath, JSON.stringify(initial));
  fs.writeFileSync(calls, "");
  for (const [name, contents] of [
    ["gh", fakeGh],
    ["git", fakeGit],
    ["record-git", recordGit],
    ["curl", fakeCurl],
  ])
    fs.writeFileSync(path.join(bin, name), contents, { mode: 0o700 });
  const childEnv = {
    ...env,
    TMPDIR: temporary,
    TMP: temporary,
    TEMP: temporary,
    PATH: `${bin}${path.delimiter}${env.PATH}`,
    RELEASE_TEST_STATE: statePath,
    RELEASE_TEST_CALLS: calls,
    RELEASE_TEST_PUSHES: path.join(root, "pushes.jsonl"),
    RELEASE_TEST_LEAKS: path.join(root, "leaks.jsonl"),
    RELEASE_TEST_CURL: path.join(root, "curl.jsonl"),
    RELEASE_TEST_BARE: bare,
    GITHUB_REPOSITORY: "hebbianai/dure",
    GITHUB_REF: "refs/heads/main",
    GITHUB_EVENT_NAME: "workflow_dispatch",
    GITHUB_SHA: sourceSha,
    RELEASE_SOURCE_SHA: sourceSha,
    REQUESTED_SOURCE_REF: "main",
    GITHUB_ACTOR: "release-admin",
    GITHUB_TRIGGERING_ACTOR: "release-admin",
    GITHUB_RUN_ID: "239",
    GITHUB_RUN_ATTEMPT: "1",
    RELEASE_BUMP: "patch",
    RELEASE_VERIFICATION: "full",
    GH_TOKEN: "fixture-token",
    GITHUB_OUTPUT: path.join(root, "github-output"),
    DURE_RELEASE_DOWNLOAD_RETRY_MS: "1",
    DURE_RELEASE_FEED_READBACK_POLL_MS: "1",
    DURE_RELEASE_FEED_READBACK_WAIT_MS: "1000",
    DURE_RELEASE_FEED_POLL_MS: "1",
    DURE_RELEASE_FEED_WAIT_MS: "20",
  };
  const state = () => JSON.parse(fs.readFileSync(statePath));
  const change = (values) =>
    fs.writeFileSync(statePath, JSON.stringify({ ...state(), ...values }));
  return {
    root,
    repo,
    bare,
    original,
    linuxOriginal,
    published,
    candidate,
    sourceSha,
    tagSha,
    git,
    env: childEnv,
    state,
    change,
    // Another candidate of the same source, as the release's candidate job makes it
    // when a published release is newer than the source's versions (#1598).
    prepareCandidate(outputDirectory, publishedVersion) {
      git("switch", "--detach", sourceSha);
      const manifest = prepareReleaseCandidate({
        root: repo,
        baseSha: sourceSha,
        bumpKind: "patch",
        outputDirectory,
        publishedVersion,
        updateLocks,
      });
      git("reset", "--quiet", "--hard", sourceSha);
      return manifest;
    },
    calls: () =>
      fs
        .readFileSync(calls, "utf8")
        .trim()
        .split("\n")
        .filter(Boolean)
        .map((line) => JSON.parse(line)),
    run(script, ...argv) {
      return spawnSync(process.execPath, [script, ...argv], {
        cwd: repo,
        env: childEnv,
        encoding: "utf8",
        maxBuffer: 4 * 1024 * 1024,
      });
    },
  };
}
