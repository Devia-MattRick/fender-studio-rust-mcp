// studio-one-mcp edit task ("Musical Functions/MCP Edit").
//
// Studio One hands an edit task the notes of the selected parts (context.iterator)
// and the editing functions its own Musical Functions use (context.functions).
// The bridge writes the operations to mailbox/edit-request.json, selects a
// track's parts, runs this task's command, and reads mailbox/edit-result.json.
// prepareEdit asks for no dialog, so none opens.
//
// Beats in a request are the song's quarter-note beats, as live_notes reports
// them (startTime.musical). Reading and writing differ on Studio Pro 8:
//  - read: note.startTime.time is the song beat (musical - time = 0 there). Each
//    part still gets a read offset (song beat = time + offset), from
//    startTime.musical, else from the bridge's view of the part's notes.
//  - write: moveEvent(note, t) counts t from the part, by an offset that differs
//    between parts: an imported part at beat 4.25 put a note asked for at X at
//    X + 3.25 (part start - 1; moving every note by -3.25 left them all where
//    they were), a new part at 52.453 at X + 52.453 (its start). So the first
//    move in a part is read back to measure that write offset (guessed as part
//    start - 1 first) and fixed on the spot; the part's other moves use it.
// Nothing here may throw or call an unchecked host member: in Studio One that
// pops a modal Scripting Error dialog.
include_file("McpEditConfig.js");

function mcpUrl(name) {
	return Host.Url(McpEditConfig.mailbox + name);
}

function mcpRead(name) {
	if (!Host.IO.File(mcpUrl(name)).exists()) return null;
	var f = Host.IO.openTextFile(mcpUrl(name), "utf-8");
	if (!f) return null;
	var text = f.readLine();
	f.close();
	if (typeof text !== "string" || !text) return null;
	var value = null;
	try { value = JSON.parse(text.replace(/^﻿/, "")); } catch (_) { value = null; }
	return value;
}

function mcpWrite(name, value) {
	var f = Host.IO.createTextFile(mcpUrl(name), "utf-8");
	if (!f) return;
	f.writeString(JSON.stringify(value) + "\n");
	f.close();
}

function mcpHas(obj, key) {
	return !!obj && typeof obj[key] === "function";
}

function mcpClamp(v, lo, hi) {
	return Math.max(lo, Math.min(hi, v));
}

function mcpStart(note) {
	return note.startTime && typeof note.startTime.time === "number" ? note.startTime.time : null;
}

function mcpLength(note) {
	var s = mcpStart(note);
	return s !== null && note.endTime && typeof note.endTime.time === "number" ? note.endTime.time - s : null;
}

function mcpMusical(note) {
	return note.startTime && typeof note.startTime.musical === "number" ? note.startTime.musical : null;
}

// A part's first notes as [beat - first beat, pitch] and its first beat.
function mcpShape(list, startOf) {
	var rows = [];
	for (var i = 0; i < list.length; i++) { var s = startOf(list[i]); if (s !== null) rows.push([s, list[i].pitch]); }
	rows.sort(function (a, b) { return a[0] - b[0] || a[1] - b[1]; });
	var out = [];
	for (var k = 0; k < rows.length && k < 8; k++) out.push([rows[k][0] - rows[0][0], rows[k][1]]);
	return { min: rows.length ? rows[0][0] : null, shape: out, count: rows.length };
}

function mcpSameShape(a, b) {
	if (!a || !b || a.length !== b.length) return false;
	for (var i = 0; i < a.length; i++) if (!a[i] || a[i][1] !== b[i][1] || Math.abs(a[i][0] - b[i][0]) > 0.01) return false;
	return true;
}

// Groups the notes by part (region); for each: the read offset (song beat - note
// time), the bridge's part it matches (req.parts: startBeat, count, minBeat,
// shape) and from that the first guess of the write offset.
function mcpRegions(notes, parts, activeRegion) {
	var regions = [];
	function regionOf(r) {
		for (var i = 0; i < regions.length; i++) if (regions[i].region === r) return regions[i];
		var g = { region: r, notes: [], offset: null, via: null, part: null, write: null, wguess: 0, wvia: null };
		regions.push(g);
		return g;
	}
	for (var i = 0; i < notes.length; i++) regionOf(notes[i].region || null).notes.push(notes[i]);
	if (!regions.length && activeRegion) regionOf(activeRegion);
	parts = parts && typeof parts.length === "number" ? parts : [];
	var used = [];
	function take(R, p) { used.push(p); R.part = parts[p]; }
	for (var g = 0; g < regions.length; g++) {
		var R = regions[g];
		for (var k = 0; k < R.notes.length && R.offset === null; k++) {
			var m = mcpMusical(R.notes[k]), t = mcpStart(R.notes[k]);
			if (m !== null && t !== null) { R.offset = m - t; R.via = "musical"; }
		}
		var mine = mcpShape(R.notes, mcpStart);
		for (var p = 0; p < parts.length && !R.part; p++) {
			if (used.indexOf(p) >= 0 || !parts[p] || parts[p].count !== mine.count) continue;
			var same = (parts.length === 1 && regions.length === 1) || mcpSameShape(parts[p].shape, mine.shape);
			if (R.offset !== null && mine.min !== null && typeof parts[p].minBeat === "number") same = same && Math.abs(parts[p].minBeat - (mine.min + R.offset)) < 0.01;
			if (same) take(R, p);
		}
		if (R.offset === null && R.part && typeof R.part.minBeat === "number" && mine.min !== null) { R.offset = R.part.minBeat - mine.min; R.via = "notes"; }
	}
	for (var h = 0; h < regions.length; h++) {
		var Q = regions[h];
		if (!Q.part && !Q.notes.length) for (var e = 0; e < parts.length; e++) if (used.indexOf(e) < 0 && parts[e] && parts[e].count === 0) { take(Q, e); break; }
		if (!Q.part && parts.length === 1 && regions.length === 1) Q.part = parts[0];
		if (Q.offset === null) { Q.offset = 0; Q.via = "assumed"; }
		Q.wguess = Q.part && typeof Q.part.startBeat === "number" ? Q.part.startBeat - 1 : 0;
	}
	return regions;
}

function mcpRegionOf(regions, note) {
	var r = note.region || null;
	for (var i = 0; i < regions.length; i++) if (regions[i].region === r) return regions[i];
	return regions.length === 1 ? regions[0] : null;
}

function mcpOffsetOf(regions, note) {
	var R = mcpRegionOf(regions, note);
	return R ? R.offset : 0;
}

// Puts a note's start on a song beat. The first time in a part it reads the
// note back to find the part's write offset (see the top); returns an error
// text if the note did not land.
function mcpMoveTo(fns, R, note, beat) {
	var t = beat - R.offset; // the note time to read back
	if (R.write !== null) { fns.moveEvent(note, t - R.write); return null; }
	var tries = [R.wguess];
	fns.moveEvent(note, t - R.wguess);
	for (var k = 0; k < 3; k++) {
		var got = mcpStart(note);
		if (got === null) return "could not read the note back";
		if (Math.abs(got - t) < 1e-4) { R.write = tries[tries.length - 1]; R.wvia = k ? "measured" : "part start - 1"; return null; }
		var w = tries[tries.length - 1] + (got - t);
		if (tries.indexOf(w) >= 0) break;
		tries.push(w);
		fns.moveEvent(note, t - w);
	}
	return "a note did not land on beat " + Math.round(beat * 1000) / 1000;
}

// filter: { pitch, pitches: [], from, to } (song beats; from inclusive, to exclusive)
function mcpMatch(note, filter, offset) {
	if (!filter) return true;
	if (typeof filter.pitch === "number" && note.pitch !== filter.pitch) return false;
	if (filter.pitches && filter.pitches.indexOf && filter.pitches.indexOf(note.pitch) < 0) return false;
	var s = mcpStart(note);
	if (s !== null) s += offset || 0;
	if (typeof filter.from === "number" && (s === null || s < filter.from - 1e-6)) return false;
	if (typeof filter.to === "number" && (s === null || s >= filter.to - 1e-6)) return false;
	return true;
}

function mcpApply(context, ops, parts) {
	var fns = context.functions;
	var notes = [];
	var it = context.iterator;
	while (it && mcpHas(it, "done") && !it.done()) {
		var n = it.next();
		if (!n) break;
		notes.push(n);
	}
	var applied = [];
	var errors = [];
	var regions = mcpRegions(notes, parts, context.activeRegion);
	function report() {
		var out = [];
		for (var g = 0; g < regions.length; g++) {
			var R = regions[g];
			out.push({ notes: R.notes.length, offset: Math.round(R.offset * 1000) / 1000, via: R.via, write: R.write === null ? null : Math.round(R.write * 1000) / 1000, writeVia: R.wvia });
		}
		return out;
	}
	if (!fns) return { applied: applied, errors: ["no editing functions"], notesBefore: notes.length, regions: report() };
	// Each call lands at once, so a move can be read back (and a later op sees
	// the earlier ones).
	fns.executeImmediately = true;
	var gone = [];
	var stop = false;
	for (var i = 0; i < ops.length && !stop; i++) {
		var op = ops[i] || {};
		var count = 0;
		var hit = [];
		for (var k = 0; k < notes.length; k++) if (gone.indexOf(notes[k]) < 0 && mcpMatch(notes[k], op.filter, mcpOffsetOf(regions, notes[k]))) hit.push(notes[k]);
		switch (op.op) {
			case "transpose":
				if (typeof op.semitones !== "number" || !mcpHas(fns, "modifyPitch")) { errors.push("transpose needs semitones"); break; }
				for (var a = 0; a < hit.length; a++) { fns.modifyPitch(hit[a], mcpClamp(hit[a].pitch + op.semitones, 0, 127)); count++; }
				break;
			case "velocity":
				if (!mcpHas(fns, "modifyVelocity")) { errors.push("velocity not available"); break; }
				for (var b = 0; b < hit.length; b++) {
					var v = typeof op.set === "number" ? op.set : (typeof op.add === "number" ? Math.round(hit[b].velocity * 127) + op.add : null);
					if (v === null) { errors.push("velocity needs set or add"); break; }
					fns.modifyVelocity(hit[b], mcpClamp(v, 1, 127) / 127);
					count++;
				}
				break;
			case "move":
				if (typeof op.beats !== "number" || !mcpHas(fns, "moveEvent")) { errors.push("move needs beats"); break; }
				for (var c = 0; c < hit.length; c++) {
					var s0 = mcpStart(hit[c]);
					var Rc = mcpRegionOf(regions, hit[c]);
					if (s0 === null || !Rc) continue;
					var em = mcpMoveTo(fns, Rc, hit[c], Math.max(0, s0 + Rc.offset + op.beats));
					if (em) { errors.push("move: " + em + "; stopped"); stop = true; break; }
					count++;
				}
				break;
			case "length":
				if (!mcpHas(fns, "resizeEvent")) { errors.push("length not available"); break; }
				for (var d = 0; d < hit.length; d++) {
					var len = mcpLength(hit[d]);
					var nl = typeof op.set === "number" ? op.set : (typeof op.scale === "number" && len !== null ? len * op.scale : null);
					if (nl === null || nl <= 0) { errors.push("length needs set or scale (> 0)"); break; }
					fns.resizeEvent(hit[d], nl);
					count++;
				}
				break;
			case "quantize":
				// grid in beats (the server turns "1/16" into 0.25); strength 0..1.
				if (typeof op.grid !== "number" || op.grid <= 0 || !mcpHas(fns, "moveEvent")) { errors.push("quantize needs grid (beats > 0)"); break; }
				var strength = typeof op.strength === "number" ? mcpClamp(op.strength, 0, 1) : 1;
				for (var q = 0; q < hit.length; q++) {
					var sq = mcpStart(hit[q]);
					var Rq = mcpRegionOf(regions, hit[q]);
					if (sq === null || !Rq) continue;
					var bq = sq + Rq.offset;
					var target = Math.round(bq / op.grid) * op.grid;
					if (Math.abs(target - bq) < 1e-9) continue;
					var eq = mcpMoveTo(fns, Rq, hit[q], bq + (target - bq) * strength);
					if (eq) { errors.push("quantize: " + eq + "; stopped"); stop = true; break; }
					count++;
				}
				break;
			case "delete":
				if (!op.filter) { errors.push("delete needs a filter (refusing to delete every note)"); break; }
				if (!mcpHas(fns, "deleteEvent")) { errors.push("delete not available"); break; }
				for (var e = 0; e < hit.length; e++) { fns.deleteEvent(hit[e]); gone.push(hit[e]); count++; }
				break;
			case "add":
				var region = notes.length && notes[0].region ? notes[0].region : context.activeRegion;
				var Ra = null;
				for (var ra = 0; ra < regions.length; ra++) if (regions[ra].region === region) Ra = regions[ra];
				if (!region || !Ra || !mcpHas(fns, "createEvent") || !mcpHas(fns, "insertEvent")) { errors.push("add: no part to add to"); break; }
				var list = op.notes && op.notes.length ? op.notes : [];
				for (var f = 0; f < list.length; f++) {
					var spec = list[f];
					if (typeof spec.pitch !== "number" || typeof spec.beat !== "number" || typeof spec.length !== "number" || spec.length <= 0) { errors.push("add: each note needs pitch, beat, length"); continue; }
					var note = fns.createEvent("Note");
					if (!note) { errors.push("add: could not create a note"); break; }
					fns.insertEvent(region, note);
					fns.modifyPitch(note, mcpClamp(spec.pitch, 0, 127));
					fns.modifyVelocity(note, mcpClamp(typeof spec.velocity === "number" ? spec.velocity : 100, 1, 127) / 127);
					if (mcpHas(fns, "freezeVelocity")) fns.freezeVelocity(note);
					fns.resizeEvent(note, spec.length);
					var ea = mcpMoveTo(fns, Ra, note, spec.beat);
					count++;
					if (ea) { errors.push("add: " + ea + "; stopped"); stop = true; break; }
				}
				break;
			default:
				errors.push("unknown op " + op.op);
		}
		applied.push({ op: op.op, notes: count });
	}
	return { applied: applied, errors: errors, notesBefore: notes.length, regions: report() };
}

function McpEditTask() {
	this.interfaces = [Host.Interfaces.IEditTask];

	this.prepareEdit = function (context) {
		return Host.Results.kResultOk;
	};

	this.performEdit = function (context) {
		var req = mcpRead("edit-request.json");
		if (!req || !req.id || !req.ops || typeof req.ops.length !== "number") {
			mcpWrite("edit-result.json", { id: req && req.id ? req.id : null, error: "no edit request" });
			return Host.Results.kResultOk;
		}
		var r = mcpApply(context, req.ops, req.parts);
		r.id = req.id;
		mcpWrite("edit-result.json", r);
		return Host.Results.kResultOk;
	};
}

function createMcpEdit() {
	return new McpEditTask();
}
