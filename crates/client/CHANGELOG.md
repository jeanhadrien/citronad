# Changelog

## [2.0.0](https://github.com/jeanhadrien/citronad/compare/client-v1.5.0...client-v2.0.0) (2026-12-28)


### ⚠ BREAKING CHANGES

* remove the chassis shape, add the player page and History tab

### Features

* add on-foot soldier mechanic and Player/Rider pawn split ([790b2bd](https://github.com/jeanhadrien/citronad/commit/790b2bd5fc9391f53388840f22ce959d394b1a2d))
* **client-render:** show a still bike and trail corner in the look preview ([8a2fd38](https://github.com/jeanhadrien/citronad/commit/8a2fd38c88bd7051d10f5924f8a09d9a98c44d84))
* **client-ui:** add tooltips and clearer History icons ([1acb8cd](https://github.com/jeanhadrien/citronad/commit/1acb8cdc5c30e1f98b2e857deadec1ae279c6003))
* **client-ui:** cancel the queue from a paused local game ([4ebf311](https://github.com/jeanhadrien/citronad/commit/4ebf311416e9b75e596be204a43712ffbeca230f))
* **client-ui:** confirm before stopping the hosted server ([14c53a1](https://github.com/jeanhadrien/citronad/commit/14c53a171b4dfa03176ea35cee848aa945c168b3))
* **client-ui:** give every menu control one ready/busy/disabled state ([39a0250](https://github.com/jeanhadrien/citronad/commit/39a0250e97e31f514596984f332f95136ec8ffc4))
* **client-ui:** make the ranked button toggle between play and cancel ([bdf8498](https://github.com/jeanhadrien/citronad/commit/bdf8498e8de64b4672b98645beb7d640fc8ce8cf))
* **client-ui:** say loading, failed or empty, select rooms by id and show the whole board ([4dbc556](https://github.com/jeanhadrien/citronad/commit/4dbc55664c3bb3e481f004e1f9d9692c5c99e3a3))
* **client:** rebind every action and add On foot and Graphics settings ([cb0deab](https://github.com/jeanhadrien/citronad/commit/cb0deab198767723f915ebab1131a3dbfceee63a))
* **netcode:** tune input delay live from the workbench ([3eedcc7](https://github.com/jeanhadrien/citronad/commit/3eedcc70f5d1a119e36bb720ff3208a7fe0c1a46))
* **netcode:** turn on input delay by default and drop TIME-5 ([42a63eb](https://github.com/jeanhadrien/citronad/commit/42a63eba7b45d4b358fc61389b8880e444a25ded))
* **perf:** capacity command to size a server by its full rooms ([f0bb996](https://github.com/jeanhadrien/citronad/commit/f0bb99676600d9f9cb6ce8703099df072c28978e))
* remove the chassis shape, add the player page and History tab ([8954992](https://github.com/jeanhadrien/citronad/commit/89549921d22acaf8f7b23434f473259d504f7427))
* **replay:** add the replay file format, truth recorder and playback core ([9bee869](https://github.com/jeanhadrien/citronad/commit/9bee869aa6f1fad91908febe4aab0448cb998a84))
* **replay:** move truth replay transfer from game link to server-manager ([f806321](https://github.com/jeanhadrien/citronad/commit/f80632189e52a6292b47acd823f034ac43c22518))
* **replay:** netcode debug drawer showing the client's and server's timelines ([99c8a11](https://github.com/jeanhadrien/citronad/commit/99c8a114545a5830d03effba43dacb6490e3b209))
* **replay:** record matches on server and client, send the server's file, keep them on disk ([a6c3740](https://github.com/jeanhadrien/citronad/commit/a6c37403d1c209886ccbd574919caf1a1292f2c5))
* **replay:** watch saved replays: session, replays menu and viewer controls ([3a9fd46](https://github.com/jeanhadrien/citronad/commit/3a9fd46e102289b5619f535ff81451e16f5a9817))
* **server:** bench mode reports process CPU and tick lateness ([1b9e79a](https://github.com/jeanhadrien/citronad/commit/1b9e79abc9e61f05fb8a880f5620dbfe1b6d89f2))
* **tutorial:** narrow the brake corridor to 15 units after the first turn ([4f76981](https://github.com/jeanhadrien/citronad/commit/4f76981d0ddd71e8d674466c8a93cbd9382bcdd0))
* **tutorial:** teach every mechanic, one message at a time ([6a1a6b9](https://github.com/jeanhadrien/citronad/commit/6a1a6b95c0830b949776d05f1d5b40e30fbcbd00))
* **ui:** confirm before resetting a settings tab ([b4937b4](https://github.com/jeanhadrien/citronad/commit/b4937b427ae1d0b27ae68a6ce8797dbe18379af6))
* **ui:** fold on-foot controls into split settings card ([2c54f5f](https://github.com/jeanhadrien/citronad/commit/2c54f5faf2253e60b0494a997e149eb1b8274de6))
* **ui:** redesign host tab with native text inputs, file picker, and online mode placeholder ([a41b5ad](https://github.com/jeanhadrien/citronad/commit/a41b5ad2b920771fb48a33b9ca5a1486eb718277))


### Bug Fixes

* **client:** frame the preview on the bike and draw text fields one line high ([3e99a76](https://github.com/jeanhadrien/citronad/commit/3e99a76c31f4173da6059a818b95b0da45a3a682))
* **client:** highlight the key prompt, dim Load while picking and gate the look preview ([d4cc353](https://github.com/jeanhadrien/citronad/commit/d4cc353c9f714f475eaba8d0038d4feaa64750d3))
* **client:** keep one replay file per match track and remove failed saves ([830ed4c](https://github.com/jeanhadrien/citronad/commit/830ed4c95a7aaafc54d1b2e43ac86cef70b64c21))
* **netcode:** draw opponents late enough to interpolate them ([ed735e9](https://github.com/jeanhadrien/citronad/commit/ed735e9c5f79e37cd877d7a85ea3382dad7d2f44))
* **netcode:** keep a delayed turn when a resync shrinks the input delay ([4bd461e](https://github.com/jeanhadrien/citronad/commit/4bd461e0d4f787034bbc3853a133a72874a935f9))
* **replay:** add match_id secret commitment, harden GCS signing, enable official recording, raise quota, and polish UI ([87a32ca](https://github.com/jeanhadrien/citronad/commit/87a32cab715fc666b8546af06db99a21883fd16e))
* **replay:** harden the manager replay transfer after review ([0f42295](https://github.com/jeanhadrien/citronad/commit/0f42295bdaa6a9b6802f6e7ce9cb042aba3d616c))
* **replay:** make the netcode drawer show every correction where it happens ([a6d9833](https://github.com/jeanhadrien/citronad/commit/a6d9833f42de275c7f6d9f83ff855238c2138c0a))
* **replay:** record the server clock, every rollback and turn verdict, and the link ([4bc92bc](https://github.com/jeanhadrien/citronad/commit/4bc92bc34f0726d35f561cec4b1eaa47d3ff6769))
* **replay:** refuse unwanted and oversized files, prune by local save time, share the send rate ([ced52c8](https://github.com/jeanhadrien/citronad/commit/ced52c842c4d8fa04fed47fc8b35f72cc5cdef04))
* **workbench:** stop the startup panic and make the ghost params savable ([868cfbb](https://github.com/jeanhadrien/citronad/commit/868cfbb88d3dadbdf273b3f2ebc92faf2eba0285))


### Performance Improvements

* **client-ui:** run menu systems only while the menu is open ([36d19e7](https://github.com/jeanhadrien/citronad/commit/36d19e7531611baf19973291f61ab440d6128a06))
* **server:** look for the bench pacing once, not every tick ([7c546ba](https://github.com/jeanhadrien/citronad/commit/7c546ba0d03dfcebc6b0a2e722145eb7233ba2ff))

## [1.5.0](https://github.com/jeanhadrien/citronad/compare/client-v1.4.2...client-v1.5.0) (2026-12-17)


### Features

* **bots:** drop round heat and the engagement ramp ([a6cb7ae](https://github.com/jeanhadrien/citronad/commit/a6cb7aef2dccce3f95fcf08de5307c2ffc1ec309))
* **bots:** fortress goals and a team coach ([88ddfa7](https://github.com/jeanhadrien/citronad/commit/88ddfa77d168d9b5f717feaa11fb8f4231816e57))
* **bots:** team-aware bots ([3f71f2f](https://github.com/jeanhadrien/citronad/commit/3f71f2f491adf01fce506d0fe25a6616a4e01568))
* **bots:** zones read from the room's rules, lethal edges as moving walls ([a3554bd](https://github.com/jeanhadrien/citronad/commit/a3554bd8f1accc091a7f7c525de80769e48ace1e))
* **client-render:** integrate lightcycle GLB and trail-head visual coherency ([fd40354](https://github.com/jeanhadrien/citronad/commit/fd40354087885824ec02eddfc84ab255e619b248))
* **client-render:** shorten the trail-head blend to 30 units ([30ba4e4](https://github.com/jeanhadrien/citronad/commit/30ba4e4ba0aaa3760c33a47de96cfccde51f4eb7))
* **client:** raise the desktop process to above-normal priority on Windows ([298849d](https://github.com/jeanhadrien/citronad/commit/298849dc0c4d9fbe244394452df7c20582a1f9c1))
* **debug:** show each bot's goal, phase and goal target in the overlay ([b17918b](https://github.com/jeanhadrien/citronad/commit/b17918b47dae5a01b52f43349d511c8470638d9b))
* **deploy:** add the telemetry relay to Grafana Cloud ([acd17f1](https://github.com/jeanhadrien/citronad/commit/acd17f168a788d12dc34e2f7da1f68945934b1c1))
* **tools:** seed new worktrees' target from the main checkout ([c7f4bc0](https://github.com/jeanhadrien/citronad/commit/c7f4bc0e00b940f1c231f7740f19c01bcf85b7be))


### Bug Fixes

* **bots:** review fixes for the intent work ([b0815f9](https://github.com/jeanhadrien/citronad/commit/b0815f9c03bdd348d43fd4450db497379bcc85b4))
* **client-render:** draw a just-placed rider straight on its spawn ([ec42ddb](https://github.com/jeanhadrien/citronad/commit/ec42ddbefe07db1a6b4c603edfbbc5be5a325609))
* **client-session:** reset rollback metadata on disconnect and add reconnect trail test ([a40938f](https://github.com/jeanhadrien/citronad/commit/a40938fd759c6f58c265df8784b7a6ac2d8a799f))
* stuff ([57ebc38](https://github.com/jeanhadrien/citronad/commit/57ebc388f25b632bd2e3ae116574afbed89738f9))

## [1.4.2](https://github.com/jeanhadrien/citronad/compare/client-v1.4.1...client-v1.4.2) (2026-12-14)


### Bug Fixes

* **vendor:** raise WebTransport datagram HWM and cap max age for Chromium ([2d6f368](https://github.com/jeanhadrien/citronad/commit/2d6f36875c998ab6e131103ced70c65c96af3d1c))

## [1.4.1](https://github.com/jeanhadrien/citronad/compare/client-v1.4.0...client-v1.4.1) (2026-12-13)


### Bug Fixes

* **client-session:** make automatic tick-rate rejoin transparent ([799d053](https://github.com/jeanhadrien/citronad/commit/799d0531e62cfd83ab1ef0bfea8aba5cf5ed71d0))
* **vendor:** stop shifting server-tick HistoryDiffReceiver on timeline sync ([05235f6](https://github.com/jeanhadrien/citronad/commit/05235f6af5b83f37e850137ef4cf7e520976edd9))


### Performance Improvements

* **client:** run main and render schedules single-threaded ([b5e70cf](https://github.com/jeanhadrien/citronad/commit/b5e70cf0d158899b4841563881a4c98e18df2c26))

## [1.4.0](https://github.com/jeanhadrien/citronad/compare/client-v1.3.1...client-v1.4.0) (2026-12-13)


### Features

* **client-render:** scale camera height and pitch with speed ([92df5ad](https://github.com/jeanhadrien/citronad/commit/92df5adeb9cb3f35c1258ef2d9811e86acff5bf0))
* **client-ui:** migrate UI from ratatui to bevy_ui and bevy_flair ([e549063](https://github.com/jeanhadrien/citronad/commit/e5490639f4db5fb039b58557848ed7a4ffe5ef38))
* **client:** render zones, team colors, team scoreboard, announcements, and mode picker ([a6dd71a](https://github.com/jeanhadrien/citronad/commit/a6dd71acd365bd85a8869129085cecdda29b4c0a))
* **game:** add ModeDirector seam, zones, teams, and paused countdown ([b6f39c6](https://github.com/jeanhadrien/citronad/commit/b6f39c67ee644324f1351a2cc2ef40768888717d))
* **host:** add mode preset selector to host menu ([df76240](https://github.com/jeanhadrien/citronad/commit/df762400a8ac4ae79d4bf89f6215987a0e7d625d))
* **observability:** add /debug/stats endpoint, deeper server/client timings, and Shift+F3 diagnostic bundle ([82c57b2](https://github.com/jeanhadrien/citronad/commit/82c57b284997c1bbf1e157db96a52cc0d8d105e8))
* **scene:** support inline mode tables, inner walls, and presets ([18c4aad](https://github.com/jeanhadrien/citronad/commit/18c4aad4501bf512262d2f22333fd2f1e77b4a47))
* **server:** replicate zones, teams, announcements, and mode name ([e42fb8b](https://github.com/jeanhadrien/citronad/commit/e42fb8b9274b9711c7cdbffb69b9c4af3eda298b))
* **shared:** add teams, zones, spawn layouts, and mode rules ([e4b8c9c](https://github.com/jeanhadrien/citronad/commit/e4b8c9c0e55bbce501d03c616a5b43876309780d))
* **shared:** invert rubber regen with post-drain delay and tuning updates ([f0d71a6](https://github.com/jeanhadrien/citronad/commit/f0d71a64831958e6cd1b176ec61bf8941dbb2471))


### Bug Fixes

* address code-review nits ([1c1957b](https://github.com/jeanhadrien/citronad/commit/1c1957b2ee6aaf4a95db38d9f0f6ba0efb43dfb0))
* address Opus review findings on mode validation, rollback freeze, and respawns ([bac0ef8](https://github.com/jeanhadrien/citronad/commit/bac0ef8626522d27a296aef60bd6a91ca5e888ee))
* **observability:** harden /debug/stats, fix post/traffic/resync accuracy, and compact Shift+F3 bundle ([8237415](https://github.com/jeanhadrien/citronad/commit/823741519d87be921a84575d22933406c080074e))
* **server:** stop sending player addresses to clients; repoint moved spec paths ([8457553](https://github.com/jeanhadrien/citronad/commit/8457553150250fbe73055f7227333b518b76ec94))


### Performance Improvements

* **protocol:** merge rider components and stop replicating derived state ([7a221af](https://github.com/jeanhadrien/citronad/commit/7a221af4b3c843349678460fa19241962d0307a8))
* **server:** run the main loop once per tick instead of every 1 ms ([4719e64](https://github.com/jeanhadrien/citronad/commit/4719e648a0095e3d5108fcf7e7c0c911213078b6))
* **server:** send Drive only to its owner and tick outputs to the others ([1d56f25](https://github.com/jeanhadrien/citronad/commit/1d56f258b018d134e95aae21ec09e64701fa2182))
* **vendor:** backport replicon change-collection speedups ([bb75e74](https://github.com/jeanhadrien/citronad/commit/bb75e74f34782890d9a0e6419af994603f9bf021))

## [1.3.1](https://github.com/jeanhadrien/citronad/compare/client-v1.3.0...client-v1.3.1) (2026-12-04)


### Bug Fixes

* **release:** sync Cargo.lock with the 1.3.0 crate versions ([68fff91](https://github.com/jeanhadrien/citronad/commit/68fff91bb1525f4d828d3430d39839347e4411b3))

## [1.3.0](https://github.com/jeanhadrien/citronad/compare/client-v1.2.0...client-v1.3.0) (2026-12-04)


### Features

* **net:** replicate Trail as per-tick diffs ([a272b2c](https://github.com/jeanhadrien/citronad/commit/a272b2c4af444fc36ce72890306c1fd5fd2a7f2e))


### Bug Fixes

* **vendor:** backport bevy_replicon diff cursor fixes from 0.44.3 ([63b141f](https://github.com/jeanhadrien/citronad/commit/63b141f9073fd95d284a5f7520c9519098e24158))

## [1.2.0](https://github.com/jeanhadrien/citronad/compare/client-v1.1.0...client-v1.2.0) (2026-12-04)


### Features

* **audio:** stream the music bed instead of decoding it whole ([77678b0](https://github.com/jeanhadrien/citronad/commit/77678b04c47c62410ed3436be0d8a8069a7f9de4))
* **server:** 60 Hz official room, bot fill to 3 riders, client adopts the server's tick rate ([bb1b936](https://github.com/jeanhadrien/citronad/commit/bb1b9363814bed77d170c59088f35a472ef3058a))

## [1.1.0](https://github.com/jeanhadrien/citronad/compare/client-v1.0.0...client-v1.1.0) (2026-11-29)


### Features

* **audio:** use Orbital as the music bed and retune the mix ([7f71e07](https://github.com/jeanhadrien/citronad/commit/7f71e07faad235268916ac4c504175425be089f4))
* bot tuning in seconds, converted to ticks when a brain is built (P7, S8) ([f7ea6db](https://github.com/jeanhadrien/citronad/commit/f7ea6db55bed456257d0615f744998a137be4023))
* brake with tank, HUD gauge and brake light ([689be05](https://github.com/jeanhadrien/citronad/commit/689be0512173c60f317873e6e1d30fa29e860360))
* **client:** add an overcast light to the 3D world ([bb6bdc1](https://github.com/jeanhadrien/citronad/commit/bb6bdc1bc21f7a1fec5509133db85b2d1e73efde))
* **client:** ASCII logo above the main menu, sweeping in ([cf1b6fb](https://github.com/jeanhadrien/citronad/commit/cf1b6fb47129b9d54d2310e0db4ae0079b30ce3e))
* **client:** audio engine, buses, sound bank and the menu blip ([912c091](https://github.com/jeanhadrien/citronad/commit/912c0913b1ae2cc50f11994ce7162615c67674a4))
* **client:** audio settings screen, F8 mute, and audio assets in web and release builds ([cca699f](https://github.com/jeanhadrien/citronad/commit/cca699fa355e2615a80713ed652f45b2cdbbdbc1))
* **client:** bench mode for the client-frame target ([176852b](https://github.com/jeanhadrien/citronad/commit/176852badb86ce82cf40ce1000e7e192a7e27917))
* **client:** draw riders as solid shapes and name tags as billboards ([e351a0b](https://github.com/jeanhadrien/citronad/commit/e351a0bb2aecbd2786d8d5b827a53941856e76c4))
* **client:** draw trails and walls as solid meshes ([bed0b06](https://github.com/jeanhadrien/citronad/commit/bed0b06f102ff1fba03dcf133f4ab22444caef80))
* **client:** draw world lines at a fixed world width at any zoom ([cc5d89a](https://github.com/jeanhadrien/citronad/commit/cc5d89a2e84b7e715e29890924f075e8a5bc1e2e))
* **client:** exact-spring follow camera, sim velocity, glide on top ([4dc1f19](https://github.com/jeanhadrien/citronad/commit/4dc1f19b0b844febeb8d415c3008e7ce7a014493))
* **client:** Grid '82 default theme, camera rotation on, theme-colored chat events ([c303c42](https://github.com/jeanhadrien/citronad/commit/c303c42286737cee43a8ffca14c08dee2a00bdcd))
* **client:** Host a server, Stop server and Join my server in the menu ([1502b3f](https://github.com/jeanhadrien/citronad/commit/1502b3f1878c42acfeddc3ce3060b20ad9d12341))
* **client:** host state and shutdown for a client-hosted server ([5b88d7e](https://github.com/jeanhadrien/citronad/commit/5b88d7e0ed8ea9cc84c40e18e8481d6016ad84ed))
* **client:** match, tutorial, menu and session cues, and the workbench Audio tab ([ad31800](https://github.com/jeanhadrien/citronad/commit/ad3180053390346fad7dbbc71788d6ff10688e73))
* **client:** menu spec, menu follows the on-screen game, telemetry opt-in ([13fdb96](https://github.com/jeanhadrien/citronad/commit/13fdb96b06971d0743d9c2303e3d884ea2c237c5))
* **client:** music director with phase layers, bar timing, stingers and ducks ([ed3a897](https://github.com/jeanhadrien/citronad/commit/ed3a89775522f92d77d84bc60b52be97c28b6f1d))
* **client:** params resources for the client constants (P1b) ([24c2b69](https://github.com/jeanhadrien/citronad/commit/24c2b6933f1512f5efc24471f3a0c2f26d2a3116))
* **client:** pixel-sharp terminal grid on the font's strike ladder ([9ab6067](https://github.com/jeanhadrien/citronad/commit/9ab60676f78d371537cab4930ab4e00f90056e61))
* **client:** player names in their rider's color on the scoreboard and kill feed ([fc4e49b](https://github.com/jeanhadrien/citronad/commit/fc4e49b39b482c5922ce7e1463a9c3e982460575))
* **client:** positional death, respawn, speed and rubber cues, silent under fog ([12f5469](https://github.com/jeanhadrien/citronad/commit/12f54693e7543588a3f6cea9c71c02bbdddb06c1))
* **client:** random player name on first launch ([0c4b0d5](https://github.com/jeanhadrien/citronad/commit/0c4b0d58407b32ff243d6bb75be30d47bae8fd0a))
* **client:** render the world through a 3D perspective camera ([e4a9991](https://github.com/jeanhadrien/citronad/commit/e4a99913738441e4b3d4574c2c625d43a4f27484))
* **client:** rider engine, grind and squeal voices ([74eff5f](https://github.com/jeanhadrien/citronad/commit/74eff5fa12595368815918f1f388e736be6f18e6))
* **client:** save, reload and hot reload of the sound bank from the workbench ([12856f3](https://github.com/jeanhadrien/citronad/commit/12856f38b4971205aa0b12055a47fe3725f8f767))
* **client:** show the rider editor preview in 3D ([e2ed1d6](https://github.com/jeanhadrien/citronad/commit/e2ed1d6d3da7e1baeecf37880002faa318332cbe))
* **client:** tachyonfx transitions and effects ([98f8474](https://github.com/jeanhadrien/citronad/commit/98f8474d67ffdf5acb630199671c967d2f7339f5))
* **client:** telemetry export for native and wasm clients ([b76d42a](https://github.com/jeanhadrien/citronad/commit/b76d42a717a90c88ba7372d8f6a6d576b02ce7b6))
* **client:** terminal UI foundation and HUD ([6c40051](https://github.com/jeanhadrien/citronad/commit/6c40051b0e95fdeab12c8812ace7161cc7bd76ab))
* **client:** terminal UI menu with keyboard and mouse focus ([f658bff](https://github.com/jeanhadrien/citronad/commit/f658bff913bff549a77add15c1b64ee347fe2198))
* **client:** terminal UI scoreboard, death overlay and chat ([a1484a3](https://github.com/jeanhadrien/citronad/commit/a1484a33338998404477ee91ff83144896b40492))
* **client:** terminal-style rider name tags ([f142b50](https://github.com/jeanhadrien/citronad/commit/f142b509a976ed7fb57528fe391ae3dba489059b))
* **client:** trail material with lit base, see-through volume, lighter top and world-anchored stripes ([b80fd33](https://github.com/jeanhadrien/citronad/commit/b80fd3315ac888384d4ee965be5d6d1becdf9fcb))
* **client:** turn click, kill-feed tick and kill chime ([2dff228](https://github.com/jeanhadrien/citronad/commit/2dff228f2bb2d1c82d065b40e68a30841811be0d))
* **client:** workbench shell with grid and effect params (P1) ([dc24031](https://github.com/jeanhadrien/citronad/commit/dc24031c9f7064b6e9d89d594bba5c8aaf0dc702))
* dead riders are not drawn, no dead-rider mark or colour ([b6fc776](https://github.com/jeanhadrien/citronad/commit/b6fc776db7978fc0c08436a184642751de216501))
* **deploy:** several official rooms per VM ([ab09636](https://github.com/jeanhadrien/citronad/commit/ab096362d1fd86debfad0a1b147b030b60c752b0))
* flat grind strength, retuned defaults, editable-constants rule ([8cf9f97](https://github.com/jeanhadrien/citronad/commit/8cf9f97fb77070ab2c009b8e3521ee2906e10971))
* **fog:** client fog layer with cone, proximity, glow and sparks ([15b19ee](https://github.com/jeanhadrien/citronad/commit/15b19eedbe27f5f2770d0eff75b6e11daffc2174))
* **fog:** ghosts of seen trail legs and frozen vision of the dead ([5c85ec7](https://github.com/jeanhadrien/citronad/commit/5c85ec7f6fed31f115c18b3f418a3ca690227a7a))
* **fog:** Sparks only for riders grinding your trail ([1e89654](https://github.com/jeanhadrien/citronad/commit/1e89654ab4e3308d39a4d732a696fcebda8428b0))
* **game:** a positive Seated marker for non-human riders ([0706382](https://github.com/jeanhadrien/citronad/commit/0706382ed6f47608c9be5a7721a194a395ddde63))
* kill feed in chat ([59dee8e](https://github.com/jeanhadrien/citronad/commit/59dee8e07a70585212743f1c2d7bb7c813c1c93f))
* match physics and arena as replicated room data (P2b) ([f23314d](https://github.com/jeanhadrien/citronad/commit/f23314d16c4cce9fae4ae2c92fae360af4b0123e))
* minimum turn interval between two executed turns ([67c66a5](https://github.com/jeanhadrien/citronad/commit/67c66a58c74cd28f79b37e8d45372fe59ad955fd))
* **overlay:** F3 performance overlay with client frame and net figures ([219a384](https://github.com/jeanhadrien/citronad/commit/219a38410d9a513de9e2ae2e44b3761a1003ce7a))
* **overlay:** server figures in the Full performance overlay ([769b06c](https://github.com/jeanhadrien/citronad/commit/769b06ccc8e79b6d1ec2c2e8dd215b9e2e104e8c))
* **perf:** benchmark and profile driver, lab match, server bench mode ([b2883c0](https://github.com/jeanhadrien/citronad/commit/b2883c0648ddfe6c5f15e421509f9f55465a1b0f))
* rotating follow camera, spring-smoothed position, spectator mode ([b2a598e](https://github.com/jeanhadrien/citronad/commit/b2a598e387cd2047b0a0f133b4728708a384fa49))
* **sim:** a rider never stops: exact contacts, a converging approach, f64 geometry ([de734cd](https://github.com/jeanhadrien/citronad/commit/de734cd9fb2552c5b15e8ea3cb3b273313dabcd1))
* the bots' grid follows the arena, any size and shape (P5) ([8d414b5](https://github.com/jeanhadrien/citronad/commit/8d414b5fb8530aab28992b52d9d4d8d0753f5bab))
* the game crate, the server on it, local tutorial and practice in the client ([dde8d4a](https://github.com/jeanhadrien/citronad/commit/dde8d4a989c20a322834ad41dd80a07895770a47))
* tick rate per session, hello refuses a mismatched rate, workbench Session tab (P7, S5) ([3f1a1b2](https://github.com/jeanhadrien/citronad/commit/3f1a1b24926e340811cbdd3af33518b38c8ae4e4))
* turn timing as room values read by the queue and the outbox (P6) ([78d8286](https://github.com/jeanhadrien/citronad/commit/78d82869a0a01f8262438867212fd1d376f028d5))
* **tutorial:** step file, closed goal set and a shared judge ([b715b6e](https://github.com/jeanhadrien/citronad/commit/b715b6eb4e1b853a8cc357c34b01e14bb6bff321))
* **tutorial:** tutorial director on a hosted loopback server ([85c1334](https://github.com/jeanhadrien/citronad/commit/85c1334442d2d198701ffdfb10fbefe595f1c000))
* workbench Bots tab swaps the roster and rebuilds brains at the next break (P4) ([36b3038](https://github.com/jeanhadrien/citronad/commit/36b3038a3c0c7c54c39c914f321252ccd269b8f6))
* workbench Match tab applies physics and room rules at the next break (P3) ([4b0d76c](https://github.com/jeanhadrien/citronad/commit/4b0d76cec9f6bec0baeac5c3ba1943d72f7a2d3a))


### Bug Fixes

* **client:** a finished host thread never leaves a Running view, clear stale stop flag ([316b3ef](https://github.com/jeanhadrien/citronad/commit/316b3ef06f5152c09065251a8d5ff0ad118f02e7))
* **client:** audio review fixes (round-end derez, audible ducks, server match result, web unlock, fog silence) ([eaa4c3d](https://github.com/jeanhadrien/citronad/commit/eaa4c3df239da6e7be700327ce39c58a3877cd3a))
* **client:** keep bevy_text so text2d finds its font assets ([8cbac64](https://github.com/jeanhadrien/citronad/commit/8cbac646af026db79ec80f2ef631f279766ab9de))
* **client:** keep nettest clients running without the tutorial ([2cc5cd7](https://github.com/jeanhadrien/citronad/commit/2cc5cd7ee9e8489a6777a9fe472e849f19e3a821))
* **client:** keep short trail legs, drop only exact repeated points ([0f51a71](https://github.com/jeanhadrien/citronad/commit/0f51a71de16e1d704be0d6219ae1b70c0eb58df0))
* **client:** keep the menu inside the grid on short windows ([e7e5a85](https://github.com/jeanhadrien/citronad/commit/e7e5a85040e08fd895c4f7b8077fc9e1d01dba1e))
* **client:** make blended trails write depth so they occlude by geometry ([7741334](https://github.com/jeanhadrien/citronad/commit/7741334bcb04040c7c9faa3dd83e15738062c53b))
* **client:** review fixes for the terminal UI ([50b9ac6](https://github.com/jeanhadrien/citronad/commit/50b9ac64493520086dc987328d3b73ef5c9001f2))
* **client:** size gizmo lines in pixels, draw overlays on top, lift name tags on screen ([71de1d3](https://github.com/jeanhadrien/citronad/commit/71de1d3f8c235098e1ecb6f1c6041fb9301d2c71))
* **fog:** code review fixes ([b2d1441](https://github.com/jeanhadrien/citronad/commit/b2d1441e1b0879ccac99c38305b3ff4dc7d843fe))
* **fog:** review fixes ([fc22e36](https://github.com/jeanhadrien/citronad/commit/fc22e36b192eaa7d1ef30bd3c222587ae0b19483))
* **overlay:** F3 before the rebind capture; turn tally is per connection ([bd04193](https://github.com/jeanhadrien/citronad/commit/bd0419329e0d8756b93dd955b1584cf20193d18e))
* **tutorial:** keep spawns clear of laid trails and count rubber survival after contact ([872c575](https://github.com/jeanhadrien/citronad/commit/872c575bd9dec665d6e8880db6c905e777ce915b))


### Performance Improvements

* **client:** bench records every frame per view, 25 ms hitch threshold ([de21cab](https://github.com/jeanhadrien/citronad/commit/de21cab042f942a6fee4408faea9f9e63f7e6323))
* **client:** GPU glyph-atlas terminal grid ([90e6a72](https://github.com/jeanhadrien/citronad/commit/90e6a72c53cb23421137dd1ee96a16211909c304))


### Miscellaneous Chores

* release 1.1.0 ([7a0ff87](https://github.com/jeanhadrien/citronad/commit/7a0ff87740992580cd7adecede43d0045cb3d415))

## [1.0.0](https://github.com/jeanhadrien/citronad/compare/client-v0.16.0...client-v1.0.0) (2026-11-14)


### Features

* **client:** scoreboard on Tab and HUD for match rules ([2054740](https://github.com/jeanhadrien/citronad/commit/205474022d7b271200fb3f6fe7a55d8963bb664a))


### Bug Fixes

* review findings on match rules ([656db75](https://github.com/jeanhadrien/citronad/commit/656db75d8ed66c778f4dc81212319d8cffb464d7))

## [0.16.0](https://github.com/jeanhadrien/citronad/compare/client-v0.15.0...client-v0.16.0) (2026-11-14)


### Features

* **bots:** one planner with a weight vector replaces the five strategies ([bbfe840](https://github.com/jeanhadrien/citronad/commit/bbfe84013c5dc294847c72ae6e1301a76e26a19f))
* rounds game mode (last rider standing over X rounds) ([79b2ebe](https://github.com/jeanhadrien/citronad/commit/79b2ebe2149ad1f5e11edcedf2b37678ff94d97f))

## [0.15.0](https://github.com/jeanhadrien/citronad/compare/client-v0.14.0...client-v0.15.0) (2026-11-11)


### Miscellaneous Chores

* **client:** Synchronize citronad versions

## [0.14.0](https://github.com/jeanhadrien/citronad/compare/client-v0.13.0...client-v0.14.0) (2026-11-08)


### Features

* **client,nettest:** rider look screen, look nettests and docs ([b95296c](https://github.com/jeanhadrien/citronad/commit/b95296c798f78884fb97b20d89bf48b32dfceb26))
* **client:** send, persist and draw the rider look ([c7bbf3e](https://github.com/jeanhadrien/citronad/commit/c7bbf3e7c08910d042be739fc3f03df6f8d01431))
* **shared,server:** replicate a player-chosen rider look ([d8d656a](https://github.com/jeanhadrien/citronad/commit/d8d656ac73f147435c32aa21d875e1700c10ac30))
* **shared:** fingerprint contact tolerances, tie name to value, gate golden blesses on a version bump ([1c2d33e](https://github.com/jeanhadrien/citronad/commit/1c2d33e044d1ae9666ea35e2c6af8498fb703571))


### Bug Fixes

* **client:** keep a late refusal during teardown, warn on a missing ticket sender ([1e129aa](https://github.com/jeanhadrien/citronad/commit/1e129aa308bdebb8d700ec654d80a1f668ba0066))
* **client:** never let a join ticket outlive its dial ([02e88b7](https://github.com/jeanhadrien/citronad/commit/02e88b71a0bc60d1b82e651ae360a0c0ab1a18ed))
* **client:** review follow-ups for the connection state machine ([2309a55](https://github.com/jeanhadrien/citronad/commit/2309a5528e5e1a7c7e1071043ef45f15fd53bf27))

## [0.13.0](https://github.com/jeanhadrien/citronad/compare/client-v0.12.0...client-v0.13.0) (2026-11-06)


### Miscellaneous Chores

* **client:** Synchronize citronad versions

## [0.12.0](https://github.com/jeanhadrien/citronad/compare/client-v0.11.0...client-v0.12.0) (2026-11-06)


### Miscellaneous Chores

* **client:** Synchronize citronad versions

## [0.11.0](https://github.com/jeanhadrien/citronad/compare/client-v0.10.0...client-v0.11.0) (2026-11-06)


### Miscellaneous Chores

* **client:** Synchronize citronad versions

## [0.10.0](https://github.com/jeanhadrien/citronad/compare/client-v0.9.0...client-v0.10.0) (2026-11-06)


### Features

* **client:** lighter HUD: frameless meter, no speed readout, no name in badge ([d898e25](https://github.com/jeanhadrien/citronad/commit/d898e25d31696bf5d3f075f6e9dc83f55ca354ff))
* **client:** restructure main menu, leaderboard side panel ([e15211f](https://github.com/jeanhadrien/citronad/commit/e15211fa3b0a1da64f398219993720656f62d749))

## [0.9.0](https://github.com/jeanhadrien/citronad/compare/client-v0.8.0...client-v0.9.0) (2026-11-05)


### Miscellaneous Chores

* **client:** Synchronize citronad versions

## [0.8.0](https://github.com/jeanhadrien/citronad/compare/client-v0.7.0...client-v0.8.0) (2026-11-05)


### Miscellaneous Chores

* **client:** Synchronize citronad versions

## [0.7.0](https://github.com/jeanhadrien/citronad/compare/client-v0.6.0...client-v0.7.0) (2026-11-05)


### Features

* player chat (Enter to type, server-labelled broadcast, fading top-left overlay) ([3b7f079](https://github.com/jeanhadrien/citronad/commit/3b7f07940290297769e74e37b2cf46a6f35e40b6))

## [0.6.0](https://github.com/jeanhadrien/citronad/compare/client-v0.5.0...client-v0.6.0) (2026-11-05)


### Miscellaneous Chores

* **client:** Synchronize citronad versions

## [0.5.0](https://github.com/jeanhadrien/citronad/compare/client-v0.4.0...client-v0.5.0) (2026-11-05)


### Features

* **client:** gizmo particle effects (derez, rezz, grind sparks) ([846f28c](https://github.com/jeanhadrien/citronad/commit/846f28c58949a0286a4d991bd3d983cc18436964))
* **client:** ranked join with account, ticket and leaderboard ([14a3458](https://github.com/jeanhadrien/citronad/commit/14a3458242f5889473b6a7c3f8c568d050d328c2))
* **client:** render smoothing separate from sim state ([de34ec1](https://github.com/jeanhadrien/citronad/commit/de34ec19968d8a33b6e0bca06dfa402844981b1f))
* **client:** show Localhost only when a local server answers a probe ([30a5d41](https://github.com/jeanhadrien/citronad/commit/30a5d412ebda7718c0ac2cfce30431b1299cc5f2))
* **client:** Theme design tokens drive egui style and world rendering ([2c5134a](https://github.com/jeanhadrien/citronad/commit/2c5134a89e3d39fe21898b8017ebf392bca93d14))
* **manager,client:** placement via /api/play and a Play ranked button ([150bcfb](https://github.com/jeanhadrien/citronad/commit/150bcfbd5d0b8550838d0bbbe79dc4885ced3537))


### Bug Fixes

* **client:** draw grid as sprites behind trails; centralise 2D layers ([f3f4089](https://github.com/jeanhadrien/citronad/commit/f3f40891a4a6ff158b2124f4103aefa84dbac5a0))
* **client:** review follow-ups for theme and effects ([f2612e1](https://github.com/jeanhadrien/citronad/commit/f2612e177e6c69dd107c422bf05e48044e3cde2c))
* **client:** sparks follow the replicated IsSliding grind flag ([dbe106b](https://github.com/jeanhadrien/citronad/commit/dbe106ba48bc7824373e86c9f7920594143d3a52))

## [0.4.0](https://github.com/jeanhadrien/citronad/compare/client-v0.3.0...client-v0.4.0) (2026-11-02)


### Features

* **bot:** opponent memory, brain updates and BotDebug overlay (WIP) ([70f6f97](https://github.com/jeanhadrien/citronad/commit/70f6f973aa2cf277ab645f35b9dcbe9302c4c739))
* **client:** browse and join WebTransport rooms from the browser ([b1cb419](https://github.com/jeanhadrien/citronad/commit/b1cb419bc98bb894ab54c9429ce3a956f6385da6))
* **client:** compile and start in the browser (wasm32, WebGL2, WebTransport client) ([de893ad](https://github.com/jeanhadrien/citronad/commit/de893ad569c83054044dd05aef2d7bddaccf01b8))
* **labels:** local-only rider name labels via replicated DisplayName ([7380a79](https://github.com/jeanhadrien/citronad/commit/7380a794dece5019f0faa893870b903a5bc0ae4f))
* **netcode:** redundant turn delivery, coalesced acks, per-link budgets, no lost presses on predicted death ([aa4d6bf](https://github.com/jeanhadrien/citronad/commit/aa4d6bf8aeb710a0fbb7340223b861e350f5f1ef))
* **net:** execute turns at their intended tick, bounded late window ([ffe5792](https://github.com/jeanhadrien/citronad/commit/ffe57922aef3cea27d8863d4d601ba03f3b0a480))
* **net:** sequenced one-shot turn commands with server acks ([d428553](https://github.com/jeanhadrien/citronad/commit/d428553b829bfea355cd5163d124ac87f611990c))
* **server:** accept WebTransport sessions beside UDP on one server entity ([8f43c04](https://github.com/jeanhadrien/citronad/commit/8f43c0465c9e03501b634d6377b8cb823360b6e2))
* **session:** hello handshake with player name, protocol version and capacity ([68fdc14](https://github.com/jeanhadrien/citronad/commit/68fdc14f73be59e2a4a7b540c9cc8359dec04806))


### Bug Fixes

* **announce:** token auth, humans-only playerCount, loopback guard, SIGTERM unregister ([9bcef9e](https://github.com/jeanhadrien/citronad/commit/9bcef9e8173c6ba58cac8a33f578e338d1b9877f))
* **client,shared:** autoconnect/quit races, name sanitizing, protocol fingerprint, prefs and sim fixes ([9daed42](https://github.com/jeanhadrien/citronad/commit/9daed42d918f8168381c7593dec735abab165b66))
* **client:** keyboard test stamps no timeline tick; correct redundancy bandwidth in docs ([5e9f6cd](https://github.com/jeanhadrien/citronad/commit/5e9f6cd74061ab1de017b2df2f5797e04f239334))
* **client:** turn outbox follows Lightyear timeline resyncs ([9c1cba2](https://github.com/jeanhadrien/citronad/commit/9c1cba2e09793cb05fe8bff3d466fa9c42e0da62))
* **server,client:** advertise web only when open, gate query overrides, doc fixes ([4606842](https://github.com/jeanhadrien/citronad/commit/4606842c0af29b95dd1303cf6261aa0bc1e8ec4a))


### Performance Improvements

* **client:** trim bevy and bevy_egui features to 2D rendering ([784da67](https://github.com/jeanhadrien/citronad/commit/784da67a3d1353288576719420d007eed2be27a2))

## [0.3.0](https://github.com/jeanhadrien/citronad/compare/client-v0.2.0...client-v0.3.0) (2026-10-02)


### Features

* add release-please and deploy workflows ([15d11b9](https://github.com/jeanhadrien/citronad/commit/15d11b9284ad0950279779a4afcfa241cb734b1b))
* egui menu, settings and HUD with shared theme ([5dddb10](https://github.com/jeanhadrien/citronad/commit/5dddb107a8b4ebfa7066ba0eee44a5ddacdafffa))
* layout-honest key labels, physical matching unchanged ([c28acfd](https://github.com/jeanhadrien/citronad/commit/c28acfdb5eb49f873d26ac6166e63da65328bf36))
* menu ([a4ed88c](https://github.com/jeanhadrien/citronad/commit/a4ed88cb53beae906b0d717bce0f05811007aa2f))
* release workflow for Windows client + baked-in manager URL ([469615a](https://github.com/jeanhadrien/citronad/commit/469615a206281235a49942e7b4cf82b42dfd98a6))
* server-manager integration (announce + browser) with URL/host hardening ([caa6a6b](https://github.com/jeanhadrien/citronad/commit/caa6a6b1d1cc04f94ad6822a8932c11bfdcde174))
* switch to manifest config with linked versions ([619e489](https://github.com/jeanhadrien/citronad/commit/619e489fbb02610c801f03d2adfe08c8d8f25de5))

## [0.2.0](https://github.com/jeanhadrien/citronad/compare/client-v0.1.0...client-v0.2.0) (2026-10-02)


### Features

* add release-please and deploy workflows ([15d11b9](https://github.com/jeanhadrien/citronad/commit/15d11b9284ad0950279779a4afcfa241cb734b1b))
* egui menu, settings and HUD with shared theme ([5dddb10](https://github.com/jeanhadrien/citronad/commit/5dddb107a8b4ebfa7066ba0eee44a5ddacdafffa))
* layout-honest key labels, physical matching unchanged ([c28acfd](https://github.com/jeanhadrien/citronad/commit/c28acfdb5eb49f873d26ac6166e63da65328bf36))
* menu ([a4ed88c](https://github.com/jeanhadrien/citronad/commit/a4ed88cb53beae906b0d717bce0f05811007aa2f))
* release workflow for Windows client + baked-in manager URL ([469615a](https://github.com/jeanhadrien/citronad/commit/469615a206281235a49942e7b4cf82b42dfd98a6))
* server-manager integration (announce + browser) with URL/host hardening ([caa6a6b](https://github.com/jeanhadrien/citronad/commit/caa6a6b1d1cc04f94ad6822a8932c11bfdcde174))
* switch to manifest config with linked versions ([619e489](https://github.com/jeanhadrien/citronad/commit/619e489fbb02610c801f03d2adfe08c8d8f25de5))

## Changelog
