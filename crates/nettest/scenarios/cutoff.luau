session.name("Cutoff")

-- A starts behind B and picks up speed alongside B's trail.
arena.set_size(2400, 1100)
arena.set_physics({ spawn_clearance = 4 })
match.set_teams({ { name = "Chaser", hue = 215 }, { name = "Leader", hue = 45 } })
match.set_spawns({
    layout = "formation",
    teams = {
        { region = { -650, 5, -550, 10 }, heading = "right", slots = { { -600, 8 } } },
        { region = { -550, 14, -450, 19 }, heading = "right", slots = { { -536, 16 } } },
    },
})
match.configure({
    respawn = "next_round",
    last_standing = false,
    intermission_secs = 1,
    end_screen_secs = 3,
    wind_down_secs = 0,
})
