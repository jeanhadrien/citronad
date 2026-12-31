-- Free for all: one timed match, riders come back after a crash, the most
-- kills wins.

session.name("Free for all")
match.configure({
	rounds = 1,
	intermission_secs = 3,
	end_screen_secs = 8,
	round_secs = 180,
	respawn = "anytime",
	last_standing = false,
	end_without_humans_secs = 4,
	awards_points = true,
})
arena.set_turn_interval(0.03)
arena.set_physics({ on_foot = true })
bots.set_roster("builtin")

function on_death(death)
	if death.killer and death.killer ~= death.victim then
		match.add_score(death.killer, 1)
	end
end
