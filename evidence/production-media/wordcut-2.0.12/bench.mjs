import assert from 'node:assert/strict';
import {execFile} from 'node:child_process';
import {promisify} from 'node:util';
import {createRequire} from 'node:module';
import {dirname,join} from 'node:path';
import {mkdir,stat} from 'node:fs/promises';
import {randomUUID} from 'node:crypto';
import {performance} from 'node:perf_hooks';

const exec=promisify(execFile), dir=dirname(process.argv[1]);
const product='/Applications/WordCut.app/Contents/Resources';
const resources=join(product,'NativeResources'), ff=join(resources,'ffmpeg/ffmpeg');
const {createServices}=createRequire(import.meta.url)(join(product,'local-engine/native-services.cjs'));
const run=(args)=>exec(ff,args,{maxBuffer:8*1024*1024});
const silent=['-hide_banner','-loglevel','error','-nostdin','-y'];
const fixture=join(dir,'pattern.mp4'), video=join(dir,'test-1080p.mp4'), audio=join(dir,'test-audio.wav');
const signal='aformat=channel_layouts=stereo';
const clipTest=await run([...silent,'-f','lavfi','-i','testsrc2=size=1920x1080:rate=30:duration=10','-an','-c:v','libx264','-threads','6','-preset','ultrafast','-b:v','8M','-pix_fmt','yuv420p','-g','60',fixture]);
await run([...silent,'-f','lavfi','-i','sine=frequency=330:sample_rate=48000:duration=300','-af',signal,'-c:a','pcm_s16le',audio]);
await run([...silent,'-stream_loop','29','-i',fixture,'-i',audio,'-map','0:v','-map','1:a','-c:v','copy','-c:a','aac','-b:a','192k','-t','300',video]);
console.log(JSON.stringify({event:'fixture-ready',inputMB:(await stat(video)).size/1e6,audioMB:(await stat(audio)).size/1e6}));

let input=video,output='';
const data=join(dir,'data');await mkdir(data);
const service=createServices(resources,{dataRoot:data,libraryRoot:join(data,'Projects'),workingAudioRoot:join(data,'WorkingAudio'),
 waveformCacheRoot:join(data,'Waveforms'),loudnessRoot:join(data,'Loudness'),
 dialogs:{showOpenDialog:async()=>({canceled:false,filePaths:[input]}),showSaveDialog:async()=>({canceled:false,filePath:output})}});
const register=async path=>{
 input=path;
 const info=await service.invoke('media:choose',[]);
 const result=await service.invoke('media:register-path',[path,info.size,info.mtime]);
 assert(result.ok,JSON.stringify(result));
 return result.mediaId;
};
const seconds=300;
const keepRanges=[{start:0,end:seconds,silence:true}];
const exportRequest=(format,mediaId)=>{
 const slice={mediaId,start:0,end:seconds,at:0};
 const mix=[{...slice,trackId:'track-a'}];
 if(format==='mp3')return {kind:'audio',mix,keepRanges,editedDuration:seconds,startTime:0,options:{format}};
 return {kind:'video',keepRanges,editedDuration:seconds,options:{format:'mp4',resolution:'1080',withAudio:true},
  composition:{fps:30,quality:8,ratio:'16:9',resolution:1080,
   parts:[{...slice,duration:seconds,order:0,video:{x:0,y:0,scale:1,rotation:0}}],audio:mix}};
};
const decodeMeta=async path=>{
 const {stderr}=await run(['-hide_banner','-i',path]).catch(e=>({stderr:e.stderr}));
 const duration=stderr.match(/Duration: (\d+):(\d+):([\d.]+),/);
 assert(duration&&Math.abs(+duration[1]*3600 + +duration[2]*60 + +duration[3]-seconds)<.15,stderr);
 return stderr.split('\n').filter(line=>line.includes('Duration:')||/Stream.*(?:Video|Audio):/.test(line)).map(line=>line.trim());
};
const measure=async (format,mediaId,label)=>{
 output=join(dir,label+'.'+format);
 const start=performance.now(), result=await service.invoke('export:render',[randomUUID(),mediaId,exportRequest(format,mediaId)]);
 const done=performance.now();
 assert(result.ok,JSON.stringify(result));
 const saved=await service.invoke('export:save',[result.outputId,'result.'+format,'Save benchmark']);
 const end=performance.now();
 assert(saved.ok,JSON.stringify(saved));
 const streams=await decodeMeta(output);
 assert(streams.some(x=>x.includes(format==='mp4'?'1920x1080':'Audio: mp3')),JSON.stringify(streams));
 console.log(JSON.stringify({event:'result',label,renderS:(done-start)/1000,saveS:(end-done)/1000,totalS:(end-start)/1000,outputMB:(await stat(output)).size/1e6,
 hardwareDecode:result.hardwareDecode,hardwareEncode:result.hardwareEncode,timings:result.timings,fallback:result.fallback,streams}));
};
try{
 const v=await register(video);
 const a=await register(audio);
 await measure('mp4',v,'video-first');
 await measure('mp3',a,'mp3-audio-first');
 await measure('mp3',v,'mp3-from-video');
 await measure('mp4',v,'video-repeat');
 await measure('mp3',a,'mp3-audio-repeat');
}finally{await service.close();}
