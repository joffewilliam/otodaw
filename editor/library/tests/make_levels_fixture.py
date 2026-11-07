"""Reference level values; tolerance is 0.02 dB LUFS/RMS/peak and 0.002 stereo width."""
import json, math, sys
from pathlib import Path
import numpy as np
root=Path(__file__).resolve().parents[3]
sys.path.insert(0,str(root/'tools/music/daw'))
import sample_analysis as a
cases=[]
for sr,frames,ch in [(48000,48000,1),(44100,176400,2),(48000,24000,2)]:
    i=np.arange(frames,dtype=np.float64)
    left=(0.3*np.sin(2*np.pi*440*i/sr)).astype(np.float32)
    x=left[:,None] if ch==1 else np.stack((left,(0.2*np.sin(2*np.pi*440*i/sr+0.7)).astype(np.float32)),axis=1)
    mono=x.mean(axis=1); peak=float(np.abs(x).max())
    if ch==1: width,stereo=0.0,'mono'
    else:
        mid=(x[:,0]+x[:,1])*0.5; side=(x[:,0]-x[:,1])*0.5
        em=float(np.sqrt((mid.astype(np.float64)**2).mean())); es=float(np.sqrt((side.astype(np.float64)**2).mean()))
        width=round(es/(em+es+1e-12),3); stereo='mono' if es<em*10**(-50/20) else 'stereo'
    cases.append(dict(sr=sr,frames=frames,channels=ch,peak_db=round(a.to_db(peak),2),rms_db=round(a.to_db(math.sqrt(float((mono.astype(np.float64)**2).mean()))),2),loudness=round(a.short_term_lufs(x,sr),2),stereo=stereo,width=width))
(root/'editor/library/tests/levels_expected.json').write_text(json.dumps(cases,indent=2)+'\n')
