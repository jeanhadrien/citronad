-- Rounds: five last-standing rounds, the most round wins takes the match.

session.name("Rounds")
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
bots.set_roster("builtin")
