-- Sumo: a ring closes on the riders. Leaving it retires you; the last one
-- inside wins the round.

session.name("Sumo")
match.configure({
	rounds = 5,
	intermission_secs = 3,
	end_screen_secs = 8,
	round_secs = 90,
	respawn = "next_round",
	last_standing = true,
	wind_down_secs = 2,
	end_without_humans_secs = 2,
})
arena.set_turn_interval(0.03)
arena.set_size(1200, 1200)
bots.set_roster("builtin")

-- Starts around the whole arena (its half diagonal is 849), so every rider
-- begins inside.
zones.add({
	circle = { center = { 0, 0 }, radius = 850 },
	shrink = { rate = 12, min_radius = 100 },
	lethal_edge = true,
})

function on_zone_exit(event)
	if event.rider then
		event.rider:retire()
	end
end
