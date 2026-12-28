-- Plane geometry for scripts. Rectangles are { x1, y1, x2, y2 }.
local geom = {}

function geom.rect(cx, cy, w, h)
	return { cx - w / 2, cy - h / 2, cx + w / 2, cy + h / 2 }
end

function geom.in_rect(x, y, rect)
	local x1, y1, x2, y2 = rect[1], rect[2], rect[3], rect[4]
	return x >= math.min(x1, x2) and x <= math.max(x1, x2) and y >= math.min(y1, y2) and y <= math.max(y1, y2)
end

-- The two sides of a corridor along an axis-aligned polyline with right-angle
-- bends, mitred. `widths` is one number, or one per leg.
function geom.corridor(points, widths)
	local legs = #points - 1
	if legs < 1 then
		error("corridor: needs at least two points", 2)
	end
	if type(widths) == "table" and #widths ~= legs then
		error(`corridor: {legs} legs but {#widths} widths`, 2)
	end

	-- Each leg's half width along its left normal.
	local offsets = {}
	for i = 1, legs do
		local dx = points[i + 1][1] - points[i][1]
		local dy = points[i + 1][2] - points[i][2]
		if (dx == 0) == (dy == 0) then
			error(`corridor: leg {i} must run along one axis`, 2)
		end
		local width = if type(widths) == "table" then widths[i] else widths
		if not (width > 0) then
			error(`corridor: leg {i} needs a positive width`, 2)
		end
		local offset = { x = -math.sign(dy) * width / 2, y = math.sign(dx) * width / 2, flat = dy == 0 }
		if i > 1 and offset.flat == offsets[i - 1].flat then
			error(`corridor: legs {i - 1} and {i} must meet at a right angle`, 2)
		end
		offsets[i] = offset
	end

	local left, right = {}, {}
	for i, point in points do
		-- At a bend the two offsets are orthogonal: their sum is the mitre.
		local before, after = offsets[i - 1], offsets[i]
		local x = (if before then before.x else 0) + (if after then after.x else 0)
		local y = (if before then before.y else 0) + (if after then after.y else 0)
		left[i] = { point[1] + x, point[2] + y }
		right[i] = { point[1] - x, point[2] - y }
	end
	return { left = left, right = right }
end

return geom
