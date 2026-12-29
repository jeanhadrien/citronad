-- What a client plays against the roster's bots with no server: five
-- last-standing rounds of at most 90 seconds.

match.configure({
	rounds = 5,
	intermission_secs = 3,
	end_screen_secs = 8,
	round_secs = 90,
	respawn = "next_round",
	last_standing = true,
	end_without_humans_secs = 2,
})
arena.set_turn_interval(0.03)
bots.set_roster("builtin")
