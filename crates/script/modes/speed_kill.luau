-- Speed Kill: every trail kill gives the killer a burst of speed, bigger with
-- each kill of the round, and a bonus point. The burst fades like any speed
-- above cruise.

local STEP = 0.25
local CAP = 2.0

local streaks = {}
local leader, best = "-", 0

local function boost(kills)
	return math.min(1 + STEP * kills, CAP)
end

local function show()
	hud.set({
		objective = "Every kill gives a speed burst",
		counters = {
			{ label = "Max streak", value = if best > 0 then `{leader} x{best}` else "-" },
			{ label = "Top burst", value = string.format("x%.2f", boost(best)) },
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
		-- Never slower: a rider grinding a trail may already be above the burst.
		killer:set_speed_mult(math.max(killer:speed_mult() or 1, boost(kills)))
		killer:add_score(1)
		hud.announce(string.format("%s bursts to x%.2f", death.killer_name, boost(kills)))
		if kills > best then
			leader, best = death.killer_name, kills
		end
		show()
	end,
}
