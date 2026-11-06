"""Read an Ableton Live .als (gzip XML): tracks, groups, device chains, arrangement clips, notes, automation."""
import gzip
import json
import sys
import xml.etree.ElementTree as ET

path, out = sys.argv[1], sys.argv[2]
root = ET.fromstring(gzip.open(path).read())
live = root.find("LiveSet")


def val(el, tag, default=None):
    x = el.find(tag)
    return x.get("Value") if x is not None and x.get("Value") is not None else default


def name_of(tr):
    n = tr.find("Name")
    return val(n, "EffectiveName") or val(n, "UserName") or "?"


def devices(chain_parent):
    res = []
    dc = chain_parent.find(".//DeviceChain/Devices")
    if dc is None:
        return res
    for d in dc:
        item = {"type": d.tag, "on": val(d.find("On"), "Manual") if d.find("On") is not None else None}
        if d.tag in ("PluginDevice", "AuPluginDevice"):
            pi = d.find(".//PluginDesc")
            nm = None
            if pi is not None:
                for t in ("VstPluginInfo/PlugName", "Vst3PluginInfo/Name", "AuPluginInfo/Name"):
                    e = pi.find(t)
                    if e is not None:
                        nm = e.get("Value")
                        break
            item["plugin"] = nm
        un = d.find("UserName")
        if un is not None and un.get("Value"):
            item["user_name"] = un.get("Value")
        if d.tag in ("AudioEffectGroupDevice", "InstrumentGroupDevice", "MidiEffectGroupDevice", "DrumGroupDevice"):
            branches = d.findall(".//Branches/*")
            item["branches"] = len(branches)
            item["inner"] = sorted({x.tag for b in branches for x in b.findall(".//Devices/*")})
        if d.tag in ("OriginalSimpler", "MultiSampler"):
            fr = d.find(".//SampleRef/FileRef")
            if fr is not None:
                item["sample"] = val(fr, "RelativePath") or val(fr, "Path")
        res.append(item)
    return res


tempo = None
mt = live.find(".//MasterTrack")
t = mt.find(".//Tempo/Manual") if mt is not None else None
if t is not None:
    tempo = float(t.get("Value"))

tracks = []
for tr in live.find("Tracks"):
    info = {"kind": tr.tag, "name": name_of(tr), "id": tr.get("Id"),
            "group": val(tr, "TrackGroupId"), "devices": devices(tr)}
    clips = []
    for c in tr.iter("MidiClip"):
        if c.find("CurrentStart") is None:
            continue
        notes = c.findall(".//Notes/KeyTracks/KeyTrack")
        n = 0
        keys = []
        for kt in notes:
            k = int(val(kt, "MidiKey", 0))
            cnt = len(kt.findall(".//MidiNoteEvent"))
            n += cnt
            keys += [k] * cnt
        clips.append({"type": "midi", "start": float(val(c, "CurrentStart")), "end": float(val(c, "CurrentEnd")),
                      "name": val(c, "Name"), "notes": n, "keys": sorted(set(keys))})
    for c in tr.iter("AudioClip"):
        if c.find("CurrentStart") is None:
            continue
        fr = c.find(".//SampleRef/FileRef")
        clips.append({"type": "audio", "start": float(val(c, "CurrentStart")), "end": float(val(c, "CurrentEnd")),
                      "name": val(c, "Name"), "file": (val(fr, "RelativePath") or val(fr, "Path")) if fr is not None else None})
    # only arrangement clips: those under ArrangerAutomation / Events, not session ClipSlots
    arr = tr.find(".//MainSequencer/Sample/ArrangerAutomation/Events")
    arr_m = tr.find(".//MainSequencer/ClipTimeable/ArrangerAutomation/Events")
    ids = set()
    for ev in (arr, arr_m):
        if ev is not None:
            for c in ev:
                ids.add((c.tag, float(val(c, "CurrentStart")), float(val(c, "CurrentEnd"))))
    info["clips"] = [c for c in clips if (("MidiClip" if c["type"] == "midi" else "AudioClip"), c["start"], c["end"]) in ids]
    info["automation_lanes"] = len([e for e in tr.findall(".//AutomationEnvelopes/Envelopes/AutomationEnvelope")])
    vol = tr.find(".//Mixer/Volume/Manual")
    info["volume"] = float(vol.get("Value")) if vol is not None else None
    sends = tr.findall(".//Mixer/Sends/TrackSendHolder/Send/Manual")
    info["sends"] = [round(float(s.get("Value")), 3) for s in sends]
    tracks.append(info)

returns = [{"name": name_of(r), "devices": devices(r)} for r in live.find("Tracks") if r.tag == "ReturnTrack"]
master = {"devices": devices(mt)} if mt is not None else {}
json.dump({"tempo": tempo, "tracks": tracks, "master": master}, open(out, "w"), indent=1)
print("tempo", tempo, "tracks", len(tracks))
