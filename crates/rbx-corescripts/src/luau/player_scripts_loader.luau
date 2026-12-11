-- rustblox PlayerScripts loader.
--
-- The host injects this LocalScript next to the PlayerModule ModuleScript in
-- Player.PlayerScripts. It only starts the default controllers; a place script
-- may require the same module and call the getters itself.

local playerModule = script.Parent:WaitForChild("PlayerModule")
local module = require(playerModule)
if type(module) ~= "table" then
    return
end
for _, name in ipairs({ "GetControls", "GetCameras", "GetClickToMoveController" }) do
    local getter = module[name]
    if type(getter) == "function" then
        pcall(getter, module)
    end
end
