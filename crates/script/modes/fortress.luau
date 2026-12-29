-- Fortress: two teams, each with a base. A round goes to the team that
-- conquers the other base or outlives the other team.

session.name("Fortress")
match.configure({
	rounds = 5,
	intermission_secs = 3,
	end_screen_secs = 8,
	round_secs = 120,
	respawn = "next_round",
	last_standing = true,
	countdown_secs = 3,
	wind_down_secs = 3,
	end_without_humans_secs = 2,
})
arena.set_turn_interval(0.03)
bots.set_roster("builtin")

match.set_teams({
	{ name = "Blue", hue = 215 },
	{ name = "Gold", hue = 45 },
})

-- Mirrored: each team starts behind its base and rides toward the other.
match.set_spawns({
	layout = "formation",
	teams = {
		{
			region = { -665, -465, -350, 465 },
			heading = "right",
			slots = { { -600, 0 }, { -600, 100 }, { -600, -100 }, { -600, 200 }, { -600, -200 } },
		},
		{
			region = { 350, -465, 665, 465 },
			heading = "left",
			slots = { { 600, 0 }, { 600, 100 }, { 600, -100 }, { 600, 200 }, { 600, -200 } },
		},
	},
})

for _, base in { { owner = "Blue", x = -500 }, { owner = "Gold", x = 500 } } do
	zones.add({
		circle = { center = { base.x, 0 }, radius = 140 },
		owner = base.owner,
		conquest = { attack_rate = 0.2, defend_rate = 0.2, idle_regen_rate = 0.1, max_rate = 0.5 },
	})
end

-- Two bases falling on one tick claim two winners: a draw.
function on_zone_conquered(event)
	hud.announce("Fortress conquered!")
	match.end_round({ winner = event.rider, winner_team = event.team, reason = "Fortress conquered" })
end
