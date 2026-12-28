-- Speed Kill: every trail kill makes the killer faster for the rest of the
-- round and earns a bonus point.

local STEP = 0.25
local CAP = 2.0

local streaks = {}
local leader, best = "-", 0

local function boost(kills)
	return math.min(1 + STEP * kills, CAP)
end

local function show()
	hud.set({
		objective = "Every kill boosts your speed",
		counters = {
			{ label = "Max streak", value = if best > 0 then `{leader} x{best}` else "-" },
			{ label = "Top boost", value = string.format("x%.2f", boost(best)) },
		},
	})
end

return {
	on_round_start = function()
		streaks = {}
		leader, best = "-", 0
		show()
	end,

	on_death = function(death)
		local killer = death.killer
		if not killer or death.is_self then
			return
		end
		local kills = (streaks[killer] or 0) + 1
		streaks[killer] = kills
		killer:set_speed_mult(boost(kills))
		killer:add_score(1)
		audio.cue("chime")
		hud.announce(string.format("%s boosts to x%.2f", death.killer_name, boost(kills)))
		if kills > best then
			leader, best = death.killer_name, kills
		end
		show()
	end,
}
