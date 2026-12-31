-- The tutorial the client ships, for players who have never seen the game.
--
-- A message is a card over the frozen scene, a ride shows one short objective
-- line: the player never has to read and ride at once. What a step has not
-- taught yet is left out of its physics: no brake (hence no brake gauge) before
-- the last step, no rubber cost in the first.

local READ_SECS = 0.5
local RESULT_SECS = 1
local SURVIVE_SECS = 1.5
local SOLO_TRIES = 3
local LAST_SECS = 10

-- The corridor of the last step: six corners 70 units apart, 30 wide up to the
-- first turn and 15 after it. The guides ride loops clear of it.
local corridor = geom.corridor({
	{ -670, -100 },
	{ -450, -100 },
	{ -450, -30 },
	{ -380, -30 },
	{ -380, -100 },
	{ -310, -100 },
	{ -310, -30 },
	{ -240, -30 },
}, { 30, 15, 15, 15, 15, 15, 15 })
local left_end = corridor.left[#corridor.left]
local right_end = table.remove(corridor.right)

local STEPS = {
	-- Steering: one square to the left, then one to the right. The trail is too
	-- short to trip on and the edge only stops the player.
	{
		message = "Your bike never stops. Turn left with {left} and right with {right} to reach the squares.",
		objective = "Reach the square",
		show_keys = true,
		timeout = 60,
		physics = { trail_max_length = 30, rubber_cost = 0, brake_decel_per_sec = 0 },
		areas = { { -375, -225, -225, -75 }, { -75, 25, 75, 175 } },
		hint = { timeout = "Turn when you are level with the square." },
		riders = {
			{ name = "player", at = { -600, -300 }, heading = "+x" },
		},
	},
	-- Rubber: the edge ahead stops the player; a turn before rubber runs out
	-- saves them. Ridden twice: with a freeze in the middle, then without.
	{
		message = "Ride straight into the wall. Trust me.",
		objective = "Ride into the wall",
		timeout = 20,
		physics = { brake_decel_per_sec = 0 },
		survive = true,
		freeze = {
			rubber_below = 0.6,
			message = "The wall is draining your rubber. Turn left with {left} or right with {right} to escape!",
			after = "Riding along walls makes you faster!",
			solo = "Now without the pause. Hit the wall, then turn away in time.",
		},
		hint = { crash = "Ride straight into the wall, then turn before your rubber runs out." },
		riders = {
			{ name = "player", at = { 450, 0 }, heading = "+x" },
		},
	},
	-- Grind and cut off: the player starts in the lane between the guide's trail
	-- and the edge, close enough to grind both. The guide is too far from the
	-- edge to grind it, so it stays slower.
	{
		message = "Ride along their trail to go faster. Get ahead, then turn left with {left} to cut them off!",
		objective = "Get ahead, then cut them off",
		timeout = 9,
		physics = { brake_decel_per_sec = 0 },
		kill = "guide",
		hint = {
			trail = "Too early. Get ahead of them first, then turn left.",
			crash = "Turn left across their path once you are ahead.",
			timeout = "Cut closer in front of them, so they cannot turn away.",
		},
		riders = {
			{ name = "player", at = { -740, -542 }, heading = "+x" },
			{ name = "guide", at = { -440, -534 }, heading = "+x", trail = { { -745, -534 } } },
		},
	},
	-- Brake. The tank lasts longer than in a match so that it covers the corridor.
	{
		message = "You are too fast for these corners. Hold {brake} to brake, and steer through!",
		objective = "Hold {brake} and get out",
		timeout = 16,
		physics = { trail_max_length = 10000, brake_drain_per_sec = 0.12 },
		areas = { { -200, -48, -50, 102 } },
		hint = {
			trail = "Hold {brake} before the first corner, and keep holding it.",
			crash = "Hold {brake} before the first corner, and keep holding it.",
			timeout = "Let go of {brake} on the way out.",
		},
		riders = {
			{ name = "player", at = { -650, -100 }, heading = "+x" },
			{
				name = "guide",
				at = { left_end[1], left_end[2] + 10 },
				heading = "+y",
				trail = corridor.left,
				script = { "3.33 right", "9.60 right", "12.93 right" },
			},
			{
				name = "rival",
				at = right_end,
				heading = "+x",
				trail = corridor.right,
				script = { "5.93 right", "8.93 right" },
			},
		},
	},
}

-- One ride, from the placement to the end of its result. `last` is the fail of
-- the attempt before. Returns the fail, `kind` being nil on a pass.
local function attempt(n, step, solo, last)
	local progress = { n, #STEPS }
	local freeze = step.freeze

	arena.retire_all()
	arena.set_physics(step.physics)
	for _, rider in step.riders do
		arena.spawn(rider)
	end
	arena.pause()

	local card = {
		step = progress,
		message = (last and step.hint[last.kind]) or (solo and freeze.solo) or step.message,
		prompt = "Press {brake} to continue",
		banner = last and { text = last.label, kind = "fail" },
		show_keys = step.show_keys,
		goal_area = step.areas and step.areas[1],
	}
	hud.set(card)
	audio.cue("tick")
	task.wait_secs(READ_SECS)
	card.input_ready = true
	hud.set(card)
	task.wait_until(input.brake_pressed)
	arena.resume()

	local player = riders.player()
	local objective = step.objective
	local left = math.round(step.timeout * session.hz())
	local reached = 1
	local frozen = false
	local rubber, since_contact
	local shown_secs, shown_reached

	local function show()
		local secs = math.ceil(left / session.hz())
		secs = if secs <= LAST_SECS then secs else nil
		if secs ~= shown_secs or reached ~= shown_reached then
			shown_secs, shown_reached = secs, reached
			hud.set({
				step = progress,
				objective = objective,
				show_keys = step.show_keys,
				goal_area = step.areas and step.areas[reached],
				secs_left = secs,
			})
		end
	end

	local function judge()
		while true do
			show()
			task.wait_tick()
			left -= 1
			-- The edge of the rubber zone can count as contact with nothing paid.
			local paid = player:colliding() and rubber ~= nil and player:rubber() < rubber
			rubber = player:rubber()

			if not player:alive() then
				for _, death in events.deaths() do
					if death.victim == player and death.killer and death.killer ~= player then
						return { kind = "trail", label = `You crashed into {death.killer_name}'s trail.` }
					end
				end
				return { kind = "crash", label = "You crashed." }
			end

			if step.areas then
				local x, y = player:pos()
				if geom.in_rect(x, y, step.areas[reached]) then
					reached += 1
					if reached > #step.areas then
						return {}
					end
				end
			elseif step.survive then
				-- Survival counts from the end of the contact.
				if paid then
					since_contact = 0
				elseif since_contact and not player:colliding() then
					since_contact += 1
				end
				if since_contact and since_contact >= math.round(SURVIVE_SECS * session.hz()) then
					return {}
				end
			else
				for _, death in events.deaths() do
					if death.victim_name == step.kill and death.killer == player then
						return {}
					end
				end
			end

			if left <= 0 then
				return { kind = "timeout", label = "Out of time." }
			end

			-- Not while a turn has to wait: the turn that ends the freeze never could.
			if freeze and not solo and not frozen and player:rubber_ratio() < freeze.rubber_below and player:may_turn() then
				frozen = true
				arena.pause()
				local pause = { step = progress, message = freeze.message, pulse_rubber = true }
				hud.set(pause)
				audio.cue("tick")
				task.wait_secs(READ_SECS)
				pause.input_ready = true
				hud.set(pause)
				task.wait_until(input.turned)
				arena.resume()
				objective = freeze.after
				shown_reached = nil
			end
		end
	end

	local outcome = judge()
	local passed = outcome.kind == nil
	arena.retire_all()
	hud.set({
		step = progress,
		banner = { text = if passed then "Well done!" else outcome.label, kind = if passed then "pass" else "fail" },
	})
	audio.cue(if passed then "pass" else "fail")
	task.wait_secs(RESULT_SECS)
	return outcome
end

local function run()
	local n, solo, solo_fails = 1, false, 0
	local last
	while n <= #STEPS do
		local step = STEPS[n]
		local outcome
		task.spawn(function()
			outcome = attempt(n, step, solo, last)
		end)
		while outcome == nil and not session.no_humans() do
			task.wait_tick()
		end

		if outcome == nil then
			-- The player left: the same step again for the next one.
			task.cancel_all()
			hud.clear()
			task.wait_until(function()
				return not session.no_humans()
			end)
		elseif outcome.kind then
			last = outcome
			if solo then
				solo_fails += 1
				-- Help comes back.
				solo = solo_fails < SOLO_TRIES
			end
		else
			last, solo_fails = nil, 0
			solo = not solo and step.freeze ~= nil
			if not solo then
				n += 1
			end
		end
	end

	hud.set({
		banner = { text = "TUTORIAL COMPLETE", kind = "done" },
		message = "You know all the moves. Open the menu (Escape) to leave.",
	})
	audio.cue("done")
	session.finish()
end

return { run = run }
