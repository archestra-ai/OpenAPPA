# Changelog

## [0.54.1](https://github.com/archestra-ai/OpenAPPA/compare/v0.54.0...v0.54.1) (2027-01-01)


### Bug Fixes

* **ci:** move Archestra's ENGINE_VERSION with the pin and test the bridge ([#1211](https://github.com/archestra-ai/OpenAPPA/issues/1211)) ([0946e8c](https://github.com/archestra-ai/OpenAPPA/commit/0946e8c872d65e5c43ff00ff053839ee06bc519c))

## [0.54.0](https://github.com/archestra-ai/OpenAPPA/compare/v0.53.0...v0.54.0) (2027-01-01)


### ⚠ BREAKING CHANGES

* **google-workspace:** drop the commands in the Annotators' hint ([#1196](https://github.com/archestra-ai/OpenAPPA/issues/1196))

### Features

* **archestra:** rule the secret request tool ([#1205](https://github.com/archestra-ai/OpenAPPA/issues/1205)) ([d576e02](https://github.com/archestra-ai/OpenAPPA/commit/d576e02c7a844ae60c374fbe40097ebbb38902a3))
* **archestra:** rule the service account owned-resources tool ([#1203](https://github.com/archestra-ai/OpenAPPA/issues/1203)) ([49f3d92](https://github.com/archestra-ai/OpenAPPA/commit/49f3d925f8acc6f0b220269ed15e92cb5d21ab53))
* **runtime:** offer post-quantum key exchange by moving TLS to aws-lc-rs ([#1210](https://github.com/archestra-ai/OpenAPPA/issues/1210)) ([941bf9a](https://github.com/archestra-ai/OpenAPPA/commit/941bf9a051e8900f6d0381c35afa5149202b36eb))


### Bug Fixes

* **archestra:** rule update_kubernetes_defaults in the archestra battery ([#1186](https://github.com/archestra-ai/OpenAPPA/issues/1186)) ([969e5a1](https://github.com/archestra-ai/OpenAPPA/commit/969e5a192fa72019be6e5eb4c100e226a09db445))
* **ci:** retry the read of a just-pushed image in the staging publish ([#1208](https://github.com/archestra-ai/OpenAPPA/issues/1208)) ([5f93aaa](https://github.com/archestra-ai/OpenAPPA/commit/5f93aaa3d1fe51b2f12faed4af028f790ffbece7))


### Dependencies

* bump archestra-ai/.github from 1.50.0 to 2.1.0 ([#1192](https://github.com/archestra-ai/OpenAPPA/issues/1192)) ([028acf6](https://github.com/archestra-ai/OpenAPPA/commit/028acf65fcc729ea46541bd4841eb8b3aae2ad43))
* bump archestra-ai/.github/.github/workflows/attest-provenance.yml from 1.50.0 to 2.1.0 ([#1188](https://github.com/archestra-ai/OpenAPPA/issues/1188)) ([ff9c65c](https://github.com/archestra-ai/OpenAPPA/commit/ff9c65c253ec8c628a8459b185cedc8f8b1e5e61))
* bump archestra-ai/.github/.github/workflows/release-finalize.yml from 2.0.0 to 2.1.0 ([#1189](https://github.com/archestra-ai/OpenAPPA/issues/1189)) ([688f250](https://github.com/archestra-ai/OpenAPPA/commit/688f250b211ad3c4ce5e7bef514d17a7705251a9))
* bump archestra-ai/.github/.github/workflows/release-please.yml from 2.0.0 to 2.1.0 ([#1191](https://github.com/archestra-ai/OpenAPPA/issues/1191)) ([bae326b](https://github.com/archestra-ai/OpenAPPA/commit/bae326b23d27f28f53aaea5a0fe72b22e2a04cd1))
* bump archestra-ai/.github/.github/workflows/release-publish.yml from 2.0.0 to 2.1.0 ([#1187](https://github.com/archestra-ai/OpenAPPA/issues/1187)) ([732cf0c](https://github.com/archestra-ai/OpenAPPA/commit/732cf0c25d62ec8b83e11d2b383a3dd712709166))
* bump go.opentelemetry.io/otel/exporters/otlp/otlplog/otlploggrpc from 0.21.0 to 0.24.0 in /integrations/kagent/appa-kagent-adk-go ([#1197](https://github.com/archestra-ai/OpenAPPA/issues/1197)) ([999bc8a](https://github.com/archestra-ai/OpenAPPA/commit/999bc8a04478394830fb2b041ce3053fee9364a8))
* bump go.opentelemetry.io/otel/exporters/otlp/otlplog/otlploghttp from 0.23.0 to 0.24.0 in /integrations/kagent/appa-kagent-adk-go ([#1198](https://github.com/archestra-ai/OpenAPPA/issues/1198)) ([f48510b](https://github.com/archestra-ai/OpenAPPA/commit/f48510bf65d7c2715c221733c1068230d518a2c6))
* bump go.opentelemetry.io/otel/exporters/otlp/otlptrace/otlptracegrpc from 1.45.0 to 1.48.0 in /integrations/kagent/appa-kagent-adk-go ([#1199](https://github.com/archestra-ai/OpenAPPA/issues/1199)) ([959dae4](https://github.com/archestra-ai/OpenAPPA/commit/959dae44c568fabaa6e07ac34ff2ffba9e7108f0))
* bump go.opentelemetry.io/otel/exporters/otlp/otlptrace/otlptracehttp from 1.47.0 to 1.48.0 in /integrations/kagent/appa-kagent-adk-go ([#1202](https://github.com/archestra-ai/OpenAPPA/issues/1202)) ([dc829c4](https://github.com/archestra-ai/OpenAPPA/commit/dc829c477231dc3e2e47790156bfcb2f38e002c2))
* bump google.golang.org/genai from 1.82.0 to 1.85.0 in /integrations/kagent/appa-kagent-adk-go in the go-dependencies group ([#1190](https://github.com/archestra-ai/OpenAPPA/issues/1190)) ([19aef31](https://github.com/archestra-ai/OpenAPPA/commit/19aef3103ccf2d902087a27dd4d8ea8c69d433c0))
* bump js-yaml from 3.15.2 to 3.15.3 in /website ([#1204](https://github.com/archestra-ai/OpenAPPA/issues/1204)) ([5db59fc](https://github.com/archestra-ai/OpenAPPA/commit/5db59fc64b64a963b07aa975d0204c79acc50586))
* bump node-forge from 1.4.4 to 1.5.0 in /appa-file-tracker/sandbox-runtime ([#1184](https://github.com/archestra-ai/OpenAPPA/issues/1184)) ([cffc950](https://github.com/archestra-ai/OpenAPPA/commit/cffc95018efb194c5b646965eec08f00d07e7fee))
* bump the bun-dependencies group across 2 directories with 7 updates ([#1194](https://github.com/archestra-ai/OpenAPPA/issues/1194)) ([9527021](https://github.com/archestra-ai/OpenAPPA/commit/95270217b7371947e861261d6e1f6203f84b3549))
* bump the rust-dependencies group across 1 directory with 21 updates ([#1193](https://github.com/archestra-ai/OpenAPPA/issues/1193)) ([fc786e8](https://github.com/archestra-ai/OpenAPPA/commit/fc786e80abdacff898a2cadd40ab3d62eb690872))


### Code Refactoring

* **google-workspace:** drop the commands in the Annotators' hint ([#1196](https://github.com/archestra-ai/OpenAPPA/issues/1196)) ([43ca830](https://github.com/archestra-ai/OpenAPPA/commit/43ca8302966c98a63f2dfd0b0fceb1b1462fa7b8))


### Miscellaneous Chores

* **deps:** bump pyarrow from 25.0.1 to 26.0.1 in /bench/agentthreatbench ([#1201](https://github.com/archestra-ai/OpenAPPA/issues/1201)) ([bbff322](https://github.com/archestra-ai/OpenAPPA/commit/bbff3224c55454b80fbe4aeace2360242750d4e4))

## [0.53.0](https://github.com/archestra-ai/OpenAPPA/compare/v0.52.0...v0.53.0) (2026-12-29)


### ⚠ BREAKING CHANGES

* **google-workspace:** check what a write holds and whose text a read returns ([#1182](https://github.com/archestra-ai/OpenAPPA/issues/1182))
* **google-workspace:** the service account key checks everyone's files where it is set ([#1169](https://github.com/archestra-ai/OpenAPPA/issues/1169))

### Features

* **appa-battery:** make data rules final and catch content that loads an address ([#1172](https://github.com/archestra-ai/OpenAPPA/issues/1172)) ([f34f7da](https://github.com/archestra-ai/OpenAPPA/commit/f34f7da00d6224cf504c57361a7b968a2e0bdd36))
* **google-workspace:** cover Docs, Sheets and Slides, and keep trust on reads ([#1166](https://github.com/archestra-ai/OpenAPPA/issues/1166)) ([c022f59](https://github.com/archestra-ai/OpenAPPA/commit/c022f595933eea5187b3a5bc74ddd69b5be2fd5d))
* **google-workspace:** tag every rule with its Google server ([#1168](https://github.com/archestra-ai/OpenAPPA/issues/1168)) ([b7d7be2](https://github.com/archestra-ai/OpenAPPA/commit/b7d7be2ad93f8088e55dd5bf15bf0dad74d6d668))
* **runtime:** add MCP schema and validation checks to appa battery check ([#1170](https://github.com/archestra-ai/OpenAPPA/issues/1170)) ([32889e8](https://github.com/archestra-ai/OpenAPPA/commit/32889e801f35cfa342dd7cdd7aeb0fea6fa1c499))
* **yell:** send reports to a Sentry project ([#1185](https://github.com/archestra-ai/OpenAPPA/issues/1185)) ([064823a](https://github.com/archestra-ai/OpenAPPA/commit/064823a24971b14d82d3bf172222f99265a20556))


### Bug Fixes

* **amp:** stop the sandboxed command when a SafeBash call is cancelled ([#1180](https://github.com/archestra-ai/OpenAPPA/issues/1180)) ([81ab2d7](https://github.com/archestra-ai/OpenAPPA/commit/81ab2d7d5d0efbb4acc6e18be253c71a4e78a6ca))
* **appa-agent-python:** release the session lock before raising a refusal ([#1178](https://github.com/archestra-ai/OpenAPPA/issues/1178)) ([f4185a8](https://github.com/archestra-ai/OpenAPPA/commit/f4185a87c464995ab596cf5e0a43b74d6e959e9b))
* **ci:** compile and lint cleanly on Rust beta ([#1177](https://github.com/archestra-ai/OpenAPPA/issues/1177)) ([be3d7f9](https://github.com/archestra-ai/OpenAPPA/commit/be3d7f9851544a0117c6b5cbfef33e7b913274b9))
* **file-tracker:** label writes through dangling links and into oversized directories ([#1175](https://github.com/archestra-ai/OpenAPPA/issues/1175)) ([c7fd3fe](https://github.com/archestra-ai/OpenAPPA/commit/c7fd3fe37e99a1090d6129ada133f1089b3bad66))
* **google-workspace:** agents keep write access to a shared file they read ([#1162](https://github.com/archestra-ai/OpenAPPA/issues/1162)) ([82e1e2e](https://github.com/archestra-ai/OpenAPPA/commit/82e1e2e2d5afe03faee3f203477272f8ffe9dfd1))
* **google-workspace:** check what a write holds and whose text a read returns ([#1182](https://github.com/archestra-ai/OpenAPPA/issues/1182)) ([da48386](https://github.com/archestra-ai/OpenAPPA/commit/da48386ef4a626ae9279c31acab31ce39b3c02c2))
* **google-workspace:** the service account key checks everyone's files where it is set ([#1169](https://github.com/archestra-ai/OpenAPPA/issues/1169)) ([35ffdbe](https://github.com/archestra-ai/OpenAPPA/commit/35ffdbee910bce7fa161dc6c9fb85ea5a869ba02))
* **install:** finish when SHELL or HOME is unset ([#1174](https://github.com/archestra-ai/OpenAPPA/issues/1174)) ([5eae538](https://github.com/archestra-ai/OpenAPPA/commit/5eae538d5339e3f85a16132998ad85089bf1e219))
* **kagent-adk:** close only the run whose runner ended ([#1179](https://github.com/archestra-ai/OpenAPPA/issues/1179)) ([a348477](https://github.com/archestra-ai/OpenAPPA/commit/a34847707f8acd3bafe25151f284f977463c68df))
* **playground:** keep a chat usable after Stop and release its tool server ([#1173](https://github.com/archestra-ai/OpenAPPA/issues/1173)) ([6584f29](https://github.com/archestra-ai/OpenAPPA/commit/6584f290bf346077c3c9ee044e2ca656374aaae7))
* **runtime:** keep loopback [externals.llm] requests off the proxy and refuse redirects ([#1176](https://github.com/archestra-ai/OpenAPPA/issues/1176)) ([cda7e22](https://github.com/archestra-ai/OpenAPPA/commit/cda7e22a5e85cb22ed1091a2dd71f568e06254cc))


### Documentation

* **google-workspace:** a loading formula in a table counts as reading the file ([#1183](https://github.com/archestra-ai/OpenAPPA/issues/1183)) ([1a5870a](https://github.com/archestra-ai/OpenAPPA/commit/1a5870a1966bf96c8a3867be3831913efa2d56e3))
* **website:** simplify google-workspace battery page ([#1163](https://github.com/archestra-ai/OpenAPPA/issues/1163)) ([2c1abaa](https://github.com/archestra-ai/OpenAPPA/commit/2c1abaac0a8c009f5a47c87563a0a08c5c7c0066))
* **website:** streamline custom battery guide and add visual figures ([#1171](https://github.com/archestra-ai/OpenAPPA/issues/1171)) ([0549a36](https://github.com/archestra-ai/OpenAPPA/commit/0549a36e6b9a293a2dadbe00e12761cf25c1f86f))

## [0.52.0](https://github.com/archestra-ai/OpenAPPA/compare/v0.51.0...v0.52.0) (2026-12-23)


### ⚠ BREAKING CHANGES

* **google-workspace:** the battery checks Drive files itself, with each person's own Google login ([#1160](https://github.com/archestra-ai/OpenAPPA/issues/1160))
* **runtime:** a review names the arguments that its approval releases ([#1156](https://github.com/archestra-ai/OpenAPPA/issues/1156))
* **google-workspace:** The `multi-user` target of the google-workspace battery needs four Annotator bindings. A host that binds only `google-workspace.drive-account` must also bind `google-workspace.drive-search`, `google-workspace.file-readers` and `google-workspace.drive-readers`.

### Features

* **archestra:** rule the webhook trigger tools ([#1151](https://github.com/archestra-ai/OpenAPPA/issues/1151)) ([a24b1b3](https://github.com/archestra-ai/OpenAPPA/commit/a24b1b380927386916f3c127ae975cf7fd633865))
* **batteries:** battery scripts act with each person's own key ([#1161](https://github.com/archestra-ai/OpenAPPA/issues/1161)) ([5032d27](https://github.com/archestra-ai/OpenAPPA/commit/5032d27bd67ade853089b9b327c830cda5c207c0))
* **google-workspace:** check Drive reads and writes against who can open the file ([#1153](https://github.com/archestra-ai/OpenAPPA/issues/1153)) ([4d8f135](https://github.com/archestra-ai/OpenAPPA/commit/4d8f1351e0fe2c47b69723da2020d5387afd3534))
* **google-workspace:** the battery checks Drive files itself, with each person's own Google login ([#1160](https://github.com/archestra-ai/OpenAPPA/issues/1160)) ([bb4265c](https://github.com/archestra-ai/OpenAPPA/commit/bb4265cee699adf76b515db29f6b2c519befdd5f))


### Bug Fixes

* **appa-battery:** correct the validation and multi-user advice ([#1158](https://github.com/archestra-ai/OpenAPPA/issues/1158)) ([9dc6d1f](https://github.com/archestra-ai/OpenAPPA/commit/9dc6d1fe5941b2b78f82f12d29187b5061b60f83))
* **runtime:** a review names the arguments that its approval releases ([#1156](https://github.com/archestra-ai/OpenAPPA/issues/1156)) ([3bc0d6a](https://github.com/archestra-ai/OpenAPPA/commit/3bc0d6ab66a2a1ab0b9e144a9674a55c0892c91e))

## [0.51.0](https://github.com/archestra-ai/OpenAPPA/compare/v0.50.0...v0.51.0) (2026-12-23)


### ⚠ BREAKING CHANGES

* **runtime:** Rust callers must handle the new `offers` and `review` fields of `RemedyOutcome::NoAnswer`, the new `denied_by` field of `RemedyOutcome::Declined`, the new `Remedies::Programs` variant, and the new declined and approved results in `replay`. In replay, an authority that declines is now a mismatch, or a pass with `declined`, and no longer `could not run`. In the JSON report, `answered_by` can be `both`, and `got` can name an authority that approved or declined.

### Features

* **google-workspace:** add a multi-user target for Google Drive reads ([#1139](https://github.com/archestra-ai/OpenAPPA/issues/1139)) ([f37427f](https://github.com/archestra-ai/OpenAPPA/commit/f37427fc44430242fcaabc87baa89b96c3a3b241))
* **runtime:** check custom batteries, add the skill that writes them, and ask a person last ([#1152](https://github.com/archestra-ai/OpenAPPA/issues/1152)) ([3e8a407](https://github.com/archestra-ai/OpenAPPA/commit/3e8a4077c247e6cb8c03dc379dcb80fe24b0ca39))


### Bug Fixes

* **runtime:** leave a field out of the annotation schema when its vocabulary is empty ([#1150](https://github.com/archestra-ai/OpenAPPA/issues/1150)) ([e0c19d4](https://github.com/archestra-ai/OpenAPPA/commit/e0c19d4d97647c5cec0027ae968b30ee4f9543c4))


### Dependencies

* bump google.golang.org/genai from 1.81.0 to 1.82.0 in /integrations/kagent/appa-kagent-adk-go in the go-dependencies group ([#1146](https://github.com/archestra-ai/OpenAPPA/issues/1146)) ([ab8f5a9](https://github.com/archestra-ai/OpenAPPA/commit/ab8f5a933d062c41cfd81f230de61cda63b66336))
* bump the bun-dependencies group across 2 directories with 4 updates ([#1147](https://github.com/archestra-ai/OpenAPPA/issues/1147)) ([f74d244](https://github.com/archestra-ai/OpenAPPA/commit/f74d244fbf055eeb9478cd64add3a71a8feff7a0))


### Miscellaneous Chores

* **deps:** bump Go, x/net, DHI Python base, npm-12 and brace-expansion in images ([#1145](https://github.com/archestra-ai/OpenAPPA/issues/1145)) ([16923db](https://github.com/archestra-ai/OpenAPPA/commit/16923dba5d7d5ebf1b949dfbecd5c03e961d21d2))

## [0.50.0](https://github.com/archestra-ai/OpenAPPA/compare/v0.49.0...v0.50.0) (2026-12-19)


### ⚠ BREAKING CHANGES

* **runtime:** `StepOutcome::Mismatch` has a new `reasons` field. Code that constructs it or matches it without `..` must add the field. Read a blocked step's reasons from `reasons` instead of parsing the
* **runtime:** `StepOutcome::Mismatch` has a new `cause` field. Code that constructs it or matches it without `..` must add the field. Read the cause from `cause` instead of a `cause:` line in `feedback`.
* Remove Scope::covers_scope, Engine::denial_stands, Fact::retained_body_bytes, Log::denied_call_batch and the Step and LogStore append_holding_embedded_read methods. Use denied_call_position and per-position proposal_block for replay, and Step::append_decided for held reads.
* **runtime:** admit an embedded peer message by its id ([#1089](https://github.com/archestra-ai/OpenAPPA/issues/1089))

### Features

* **archestra:** rule the channel message tools ([#1098](https://github.com/archestra-ai/OpenAPPA/issues/1098)) ([5ae53b1](https://github.com/archestra-ai/OpenAPPA/commit/5ae53b152dde15a3bf2f0e1be012f352bd0aa8ec))
* **archestra:** rule the statistics and usage report tools ([#1124](https://github.com/archestra-ai/OpenAPPA/issues/1124)) ([11c3605](https://github.com/archestra-ai/OpenAPPA/commit/11c360576c11d39bef06041c50b72e8c73bc9109))
* **archestra:** rule the usage report tools ([#1106](https://github.com/archestra-ai/OpenAPPA/issues/1106)) ([2478dcf](https://github.com/archestra-ai/OpenAPPA/commit/2478dcfdc31931548f57243e51afafaaef72747f))
* **archestra:** rule the workload identity and federated credential tools ([#1137](https://github.com/archestra-ai/OpenAPPA/issues/1137)) ([c0b6d7c](https://github.com/archestra-ai/OpenAPPA/commit/c0b6d7c1af01f040f944dad47fd2d4da12e92f20))
* **eventlog:** persist body-detached view checkpoints in PostgreSQL ([#1101](https://github.com/archestra-ai/OpenAPPA/issues/1101)) ([580d5ef](https://github.com/archestra-ai/OpenAPPA/commit/580d5ef31d82eb56cdc04f1cde63d380f07c60b8))
* **example-agent:** declare subagent returns on the spawn call ([#1115](https://github.com/archestra-ai/OpenAPPA/issues/1115)) ([04bc061](https://github.com/archestra-ai/OpenAPPA/commit/04bc061c4f0d74dfa37019bab48ff3140c7023fd))
* **policy:** warn when a delta audience is public ([#1076](https://github.com/archestra-ai/OpenAPPA/issues/1076)) ([e0e715b](https://github.com/archestra-ai/OpenAPPA/commit/e0e715b5c701edf7d546cdaa0d86ef416e5abda1))
* **runtime:** accept a narrowing within a declared floor at the block ([#1094](https://github.com/archestra-ai/OpenAPPA/issues/1094)) ([6a3ab28](https://github.com/archestra-ai/OpenAPPA/commit/6a3ab283105bdff34a703a87f26cc067b50b5d52))
* **runtime:** admit an embedded peer message by its id ([#1089](https://github.com/archestra-ai/OpenAPPA/issues/1089)) ([413578b](https://github.com/archestra-ai/OpenAPPA/commit/413578ba5c713a20c6be88d9be9d6961800c22ce))
* **runtime:** carry a blocked replay step's reasons as typed data ([#1111](https://github.com/archestra-ai/OpenAPPA/issues/1111)) ([7704be0](https://github.com/archestra-ai/OpenAPPA/commit/7704be06f60eec0685e715ace9edcac3438be281))
* **runtime:** decide ordinary tool proposals in one batch ([#1096](https://github.com/archestra-ai/OpenAPPA/issues/1096)) ([e2e311e](https://github.com/archestra-ai/OpenAPPA/commit/e2e311ec5aaef264455e8a19a77d9437cbc8c76d))
* **runtime:** defer fan-out returns, clear ahead declarations, and strip inline spawn fields ([#1092](https://github.com/archestra-ai/OpenAPPA/issues/1092)) ([3f1a84a](https://github.com/archestra-ai/OpenAPPA/commit/3f1a84a6ae50a53ca41c787bfeeddd726667265d))
* **runtime:** expose the cause of a block with no remedy as typed data ([#1109](https://github.com/archestra-ai/OpenAPPA/issues/1109)) ([17415aa](https://github.com/archestra-ai/OpenAPPA/commit/17415aa1afc528af942c142b6e46436294ad994f))
* **runtime:** import other sessions' context labels as a logged act ([#1090](https://github.com/archestra-ai/OpenAPPA/issues/1090)) ([2d1e735](https://github.com/archestra-ai/OpenAPPA/commit/2d1e73538f87f80059839e0ff2417a5d3621d520))
* **runtime:** release parallel single spawns whose children present their bindings ([#1086](https://github.com/archestra-ai/OpenAPPA/issues/1086)) ([2bce36f](https://github.com/archestra-ai/OpenAPPA/commit/2bce36fb373ac5e261f5d8f1b08430e5ba0c829e))
* **runtime:** render a no-remedy cause into its block reasons ([#1110](https://github.com/archestra-ai/OpenAPPA/issues/1110)) ([bb2f912](https://github.com/archestra-ai/OpenAPPA/commit/bb2f91234b67ac8a96a68cb4161309a1978830fc))
* **runtime:** show the call and why it needs approval above the fold ([#1130](https://github.com/archestra-ai/OpenAPPA/issues/1130)) ([27bb09d](https://github.com/archestra-ai/OpenAPPA/commit/27bb09d1a91051788192aab49e2b8d6d989de424))
* **yell:** attach a session the report is about beside the caller's own ([#1091](https://github.com/archestra-ai/OpenAPPA/issues/1091)) ([6777d94](https://github.com/archestra-ai/OpenAPPA/commit/6777d94a4db44ab7afecad02ed49ba1f46583017))


### Bug Fixes

* **claude-code:** check subagent returns instead of scanning for maxTurns ([#1140](https://github.com/archestra-ai/OpenAPPA/issues/1140)) ([57f60f6](https://github.com/archestra-ai/OpenAPPA/commit/57f60f6c35d44b54fe2d68778c12becccd0364ed))
* **claude-code:** give SafeBash read-only defaults and alert on canary failures ([#1138](https://github.com/archestra-ai/OpenAPPA/issues/1138)) ([d816c14](https://github.com/archestra-ai/OpenAPPA/commit/d816c14eb0d380969afbb6b74b372eb5e5c86546))
* **config:** specify composition laws and keep reached confinements ([#1128](https://github.com/archestra-ai/OpenAPPA/issues/1128)) ([d333460](https://github.com/archestra-ai/OpenAPPA/commit/d3334602a99c833ee6f4fe888ecabc60d1b41bfc))
* **engine:** an unanswerable sanitizer `from` no longer empties the remedy menu ([#1085](https://github.com/archestra-ai/OpenAPPA/issues/1085)) ([6a9fc50](https://github.com/archestra-ai/OpenAPPA/commit/6a9fc50fb81374ceb394bca59e98dc8bbe36fb8e))
* **engine:** fail a recipient check over an audience level nothing can answer instead of an unrecorded integrity denial ([#1099](https://github.com/archestra-ai/OpenAPPA/issues/1099)) ([35d1b3a](https://github.com/archestra-ai/OpenAPPA/commit/35d1b3a421d5991f2f535a7fba84c41eb78f8208))
* **engine:** fail a recipient check whose level no source can answer ([35d1b3a](https://github.com/archestra-ai/OpenAPPA/commit/35d1b3a421d5991f2f535a7fba84c41eb78f8208))
* **engine:** judge a declaration's currency in the menu where the decision lands ([#1126](https://github.com/archestra-ai/OpenAPPA/issues/1126)) ([3222aa4](https://github.com/archestra-ai/OpenAPPA/commit/3222aa441f8470ec56749fde503f2f05540d5ece))
* **engine:** refute an unanswerable recipient check at once and block an unconfigured audience argument ([#1127](https://github.com/archestra-ai/OpenAPPA/issues/1127)) ([d732168](https://github.com/archestra-ai/OpenAPPA/commit/d7321687b1ba588dfadf9843279c90dbf007f068))
* **engine:** replay keeps recorded decisions instead of deciding them again ([#1125](https://github.com/archestra-ai/OpenAPPA/issues/1125)) ([7d1cca4](https://github.com/archestra-ai/OpenAPPA/commit/7d1cca4cc88b996db16887e4b0e01f33e9ca153a))
* **label-guide:** apply deployer instructions before worked examples ([#1113](https://github.com/archestra-ai/OpenAPPA/issues/1113)) ([1cb18b4](https://github.com/archestra-ai/OpenAPPA/commit/1cb18b4f9e186f8c18e486238b2dc174d2a4f1b0))
* **runtime:** avoid full history replay on long tool sessions ([#1097](https://github.com/archestra-ai/OpenAPPA/issues/1097)) ([5b40f0e](https://github.com/archestra-ai/OpenAPPA/commit/5b40f0e15c423c074fe010de6c3b1935ed9914f3))
* **runtime:** check return routes before compiling subagent schemas ([#1114](https://github.com/archestra-ai/OpenAPPA/issues/1114)) ([f30a885](https://github.com/archestra-ai/OpenAPPA/commit/f30a885ca6a03d8c0187c809dcb12fbf45ad0eb8))
* **runtime:** name missing SafeBash declarations in refusal feedback ([#1135](https://github.com/archestra-ai/OpenAPPA/issues/1135)) ([578b579](https://github.com/archestra-ai/OpenAPPA/commit/578b579a4ce0bcad7c70b40a3cf7c3b7dbd36c02))
* **runtime:** name the floor a parent should declare when a child is below it ([#1093](https://github.com/archestra-ai/OpenAPPA/issues/1093)) ([a81c903](https://github.com/archestra-ai/OpenAPPA/commit/a81c903cab155baf0fd7ed458ef995a053a42eeb))
* **runtime:** name the source of a call's missing fact and record it ([#1095](https://github.com/archestra-ai/OpenAPPA/issues/1095)) ([f9f148b](https://github.com/archestra-ai/OpenAPPA/commit/f9f148b8e86d90165da27ccf8dd02fc6fe907e26))
* **runtime:** say only that policy refused a call when no remedy is offered ([#1105](https://github.com/archestra-ai/OpenAPPA/issues/1105)) ([65e5b04](https://github.com/archestra-ai/OpenAPPA/commit/65e5b048ec6142cb3e4021309b855033643f51dd))
* **runtime:** stop telling the reviewer about a narrowing the agent accepts ([#1103](https://github.com/archestra-ai/OpenAPPA/issues/1103)) ([14ebba4](https://github.com/archestra-ai/OpenAPPA/commit/14ebba49b62ac670dc66afc026eb5bba6c801741))
* **safebash:** reach declared loopback and private hosts through the sandbox proxy ([#1129](https://github.com/archestra-ai/OpenAPPA/issues/1129)) ([44ab997](https://github.com/archestra-ai/OpenAPPA/commit/44ab99729d4dee1ca2671be92eb7ed02be84f270)), closes [#1062](https://github.com/archestra-ai/OpenAPPA/issues/1062)


### Performance Improvements

* **runtime:** reduce token overhead in block feedback and remedy replies ([#1070](https://github.com/archestra-ai/OpenAPPA/issues/1070)) ([abe5ed4](https://github.com/archestra-ai/OpenAPPA/commit/abe5ed4b4b931556a304e7347bce038d83ff574b))


### Documentation

* **contracts:** state the 512-character limit on sanitizer and authority hints ([#1087](https://github.com/archestra-ai/OpenAPPA/issues/1087)) ([45f9aac](https://github.com/archestra-ai/OpenAPPA/commit/45f9aac1abd70300c75aad8938cb710a55f25f22))


### Dependencies

* bump archestra-ai/.github from 1.45.5 to 1.46.2 ([#1080](https://github.com/archestra-ai/OpenAPPA/issues/1080)) ([b1a1ac5](https://github.com/archestra-ai/OpenAPPA/commit/b1a1ac5cc5ffa7ac73bb5970e007d6f7a13b55a5))
* bump archestra-ai/.github from 1.46.2 to 1.50.0 ([#1120](https://github.com/archestra-ai/OpenAPPA/issues/1120)) ([b3b3285](https://github.com/archestra-ai/OpenAPPA/commit/b3b3285b6042e684736692757736602c9c93f6b3))
* bump archestra-ai/.github/.github/workflows/attest-provenance.yml from 1.45.5 to 1.46.2 ([#1078](https://github.com/archestra-ai/OpenAPPA/issues/1078)) ([5fe7afc](https://github.com/archestra-ai/OpenAPPA/commit/5fe7afc7060027d903a5a75d6e8d55ab74df1c62))
* bump archestra-ai/.github/.github/workflows/attest-provenance.yml from 1.46.2 to 1.50.0 ([#1122](https://github.com/archestra-ai/OpenAPPA/issues/1122)) ([df968c1](https://github.com/archestra-ai/OpenAPPA/commit/df968c1f5f3cfc35710f03ea90b1529726811047))
* bump archestra-ai/.github/.github/workflows/release-finalize.yml from 1.45.5 to 1.46.2 ([#1079](https://github.com/archestra-ai/OpenAPPA/issues/1079)) ([588d7cf](https://github.com/archestra-ai/OpenAPPA/commit/588d7cf018c0d980f648b3cb845008dd43cd6882))
* bump archestra-ai/.github/.github/workflows/release-finalize.yml from 1.46.2 to 1.50.0 ([#1123](https://github.com/archestra-ai/OpenAPPA/issues/1123)) ([cddb55b](https://github.com/archestra-ai/OpenAPPA/commit/cddb55b867bcdb5a67eac18fc0bb0abc39f30306))
* bump archestra-ai/.github/.github/workflows/release-please.yml from 1.45.5 to 1.46.2 ([#1077](https://github.com/archestra-ai/OpenAPPA/issues/1077)) ([8491555](https://github.com/archestra-ai/OpenAPPA/commit/8491555dd441d077db6dcc1dba11a1d0cfb00cf6))
* bump archestra-ai/.github/.github/workflows/release-please.yml from 1.46.2 to 1.50.0 ([#1117](https://github.com/archestra-ai/OpenAPPA/issues/1117)) ([4124ded](https://github.com/archestra-ai/OpenAPPA/commit/4124deddae1741500402d1a88558dd2ea92fbdea))
* bump astral-sh/setup-uv from 10.4.0 to 10.4.2 ([#1121](https://github.com/archestra-ai/OpenAPPA/issues/1121)) ([dac012a](https://github.com/archestra-ai/OpenAPPA/commit/dac012a8701097854e342267be1c7c10d4222d5a))
* bump jsonschema from 0.63.1 to 0.64.0 ([#1084](https://github.com/archestra-ai/OpenAPPA/issues/1084)) ([26c23b8](https://github.com/archestra-ai/OpenAPPA/commit/26c23b815674addc4cee1a538700fe49cb82f2a6))
* bump semver from 7.8.5 to 7.8.6 in /website ([#1133](https://github.com/archestra-ai/OpenAPPA/issues/1133)) ([1410df7](https://github.com/archestra-ai/OpenAPPA/commit/1410df764c1a710c7701b1b5e74309c1af6a0e02))
* bump the bun-dependencies group across 2 directories with 4 updates ([#1081](https://github.com/archestra-ai/OpenAPPA/issues/1081)) ([45e8ba7](https://github.com/archestra-ai/OpenAPPA/commit/45e8ba727e162399f72b0602bcea4c97f5099f8d))
* bump the bun-dependencies group across 2 directories with 4 updates ([#1119](https://github.com/archestra-ai/OpenAPPA/issues/1119)) ([47484f1](https://github.com/archestra-ai/OpenAPPA/commit/47484f1da44ab8b3d4f822d02bda169080dcb572))
* bump the go-dependencies group in /integrations/kagent/appa-kagent-adk-go with 3 updates ([#1118](https://github.com/archestra-ai/OpenAPPA/issues/1118)) ([3ba6082](https://github.com/archestra-ai/OpenAPPA/commit/3ba6082b482801bc015d1cc823482c49480e5000))
* bump windows-sys from 0.61.2 to 0.101.0 ([#1083](https://github.com/archestra-ai/OpenAPPA/issues/1083)) ([02e3603](https://github.com/archestra-ai/OpenAPPA/commit/02e360378ca32249e3ffe9ee315021b363d7dfd9))


### Code Refactoring

* remove unused playground components, Rust APIs and benchmark code ([#1104](https://github.com/archestra-ai/OpenAPPA/issues/1104)) ([dafedaf](https://github.com/archestra-ai/OpenAPPA/commit/dafedaf4170041de723594f694061e11f98e99ad))


### Miscellaneous Chores

* **bench:** pin nightly canary to DeepSeek V4.1 Flash 1214 ([#1112](https://github.com/archestra-ai/OpenAPPA/issues/1112)) ([10a7a7d](https://github.com/archestra-ai/OpenAPPA/commit/10a7a7d3fa3fbfab1035f9ea4bdb2edd423696b9))
* **deps:** bump filelock from 4.2.5 to 4.3.0 in /bench/agentthreatbench ([#1073](https://github.com/archestra-ai/OpenAPPA/issues/1073)) ([c9bc283](https://github.com/archestra-ai/OpenAPPA/commit/c9bc283faaa1870ca787d199b9e36e13a259aa43))
* **deps:** bump filelock in /bench/agentthreatbench ([c9bc283](https://github.com/archestra-ai/OpenAPPA/commit/c9bc283faaa1870ca787d199b9e36e13a259aa43))
* **deps:** bump npm, node-gyp, busybox, OpenSSL, uv and Python packages in appa-kagent-adk ([#1075](https://github.com/archestra-ai/OpenAPPA/issues/1075)) ([65102dd](https://github.com/archestra-ai/OpenAPPA/commit/65102dd97f5786e6cb44cf651530c6597cc88b71))
* **deps:** bump OpenSSL to 3.5.10 in appa-runtime and git to 2.56.1 in appa-kagent-adk ([#1108](https://github.com/archestra-ai/OpenAPPA/issues/1108)) ([0527f51](https://github.com/archestra-ai/OpenAPPA/commit/0527f5110f5b09adcda96541a063a1c7a0481d6d))
* **dev:** run OpenAPPA in the zona VM ([#1036](https://github.com/archestra-ai/OpenAPPA/issues/1036)) ([0e2d408](https://github.com/archestra-ai/OpenAPPA/commit/0e2d408e2205e5f670bedad7e7cfd337f7d85563))
* **vex:** triage vulnerabilities of v0.49.0 ([#1074](https://github.com/archestra-ai/OpenAPPA/issues/1074)) ([878a060](https://github.com/archestra-ai/OpenAPPA/commit/878a060feaf95b38cdd9cd0e2335ed0b18737f4b))
* **vex:** triage vulnerabilities of v0.49.0 ([#1107](https://github.com/archestra-ai/OpenAPPA/issues/1107)) ([3775cb7](https://github.com/archestra-ai/OpenAPPA/commit/3775cb7e523592d50c3fe4f3678fe9ed7f9d7b2a))

## [0.49.0](https://github.com/archestra-ai/OpenAPPA/compare/v0.48.0...v0.49.0) (2026-12-04)


### Features

* **archestra:** rule the resource permission tools ([#1057](https://github.com/archestra-ai/OpenAPPA/issues/1057)) ([e8c9a7e](https://github.com/archestra-ai/OpenAPPA/commit/e8c9a7e752acff413c4209ece6a47da70bcf32aa))
* **engine:** structural analysis of a policy change ([#1068](https://github.com/archestra-ai/OpenAPPA/issues/1068)) ([6d94980](https://github.com/archestra-ai/OpenAPPA/commit/6d94980beacdbfed0f0f5f4ce79226eb09ecc25d))


### Bug Fixes

* **ci:** let the Archestra updater pin appa-engine and appa-policy ([#1031](https://github.com/archestra-ai/OpenAPPA/issues/1031)) ([2351f89](https://github.com/archestra-ai/OpenAPPA/commit/2351f897a0a457fc13a11b9b8c4f0dffdac269a8))
* **engine:** read an outcome's labels from what the view crossed, not from the recorded call ([#1066](https://github.com/archestra-ai/OpenAPPA/issues/1066)) ([9040bf4](https://github.com/archestra-ai/OpenAPPA/commit/9040bf4216cd04f7e82bc4e99945fc78accf50c2))
* **engine:** read Annotator pins that earlier logs stored untagged ([#1033](https://github.com/archestra-ai/OpenAPPA/issues/1033)) ([061900a](https://github.com/archestra-ai/OpenAPPA/commit/061900a84cb3913419e703730f729199115f22c9))
* **engine:** refuse a group within self, and cross a release's forwards with its chain ([#1065](https://github.com/archestra-ai/OpenAPPA/issues/1065)) ([639364c](https://github.com/archestra-ai/OpenAPPA/commit/639364cafdf0c779cc4a09649f1c3a24895aec09))
* **eventlog:** store member lists once per family and queue steps before pool checkout ([#1067](https://github.com/archestra-ai/OpenAPPA/issues/1067)) ([b3b2654](https://github.com/archestra-ai/OpenAPPA/commit/b3b265476d7cb37afc4e7a84ab54ac6e3a0d6573))


### Documentation

* **website:** drop Annotator caveat from intro ([#1060](https://github.com/archestra-ai/OpenAPPA/issues/1060)) ([6c00c3c](https://github.com/archestra-ai/OpenAPPA/commit/6c00c3cb5918454143f20827caf89526d2daff0e))


### Dependencies

* bump archestra-ai/.github from 1.31.1 to 1.45.5 ([#1046](https://github.com/archestra-ai/OpenAPPA/issues/1046)) ([9f1a05e](https://github.com/archestra-ai/OpenAPPA/commit/9f1a05e6b57dd5259069ed635dfd583a057e922e))
* bump archestra-ai/.github/.github/workflows/attest-provenance.yml from 1.45.2 to 1.45.5 ([#1047](https://github.com/archestra-ai/OpenAPPA/issues/1047)) ([a12c4ef](https://github.com/archestra-ai/OpenAPPA/commit/a12c4ef1c2fee2ef7b1f3e576dda74a137d0e34f))
* bump archestra-ai/.github/.github/workflows/release-finalize.yml from 1.32.1 to 1.45.5 ([#1049](https://github.com/archestra-ai/OpenAPPA/issues/1049)) ([7b1684b](https://github.com/archestra-ai/OpenAPPA/commit/7b1684b34d13c87999e1a00dcc464a8366bad96b))
* bump archestra-ai/.github/.github/workflows/release-please.yml from 1.32.1 to 1.45.5 ([#1048](https://github.com/archestra-ai/OpenAPPA/issues/1048)) ([5a97295](https://github.com/archestra-ai/OpenAPPA/commit/5a97295f03c04d53bae9faad01bb73151c88bfed))
* bump astral-sh/setup-uv from 10.3.3 to 10.4.0 ([#1051](https://github.com/archestra-ai/OpenAPPA/issues/1051)) ([a380de2](https://github.com/archestra-ai/OpenAPPA/commit/a380de22725c9091caaeae76a983e145bd19282f))
* bump docker/login-action from 4.7.0 to 4.8.0 ([#929](https://github.com/archestra-ai/OpenAPPA/issues/929)) ([855a593](https://github.com/archestra-ai/OpenAPPA/commit/855a59310d15a5e99d506ea244eaf9b61ba0d13d))
* bump genai and the MCP go-sdk in /integrations/kagent/appa-kagent-adk-go ([#1050](https://github.com/archestra-ai/OpenAPPA/issues/1050)) ([279fad5](https://github.com/archestra-ai/OpenAPPA/commit/279fad5e1f6ec16f77159923faf0db0df72af9c1))
* bump jsonschema from 0.61.2 to 0.63.1 ([#1053](https://github.com/archestra-ai/OpenAPPA/issues/1053)) ([3302858](https://github.com/archestra-ai/OpenAPPA/commit/330285871ebd92d46ac1445318c10dfbf605a893))
* bump node-forge from 1.4.3 to 1.4.4 in /appa-file-tracker/sandbox-runtime ([#1056](https://github.com/archestra-ai/OpenAPPA/issues/1056)) ([63bf3fc](https://github.com/archestra-ai/OpenAPPA/commit/63bf3fc497555743ec7fc84b4d8aa2bb42ac36e4))
* bump OpenCode to 2.3.0 ([#1023](https://github.com/archestra-ai/OpenAPPA/issues/1023)) ([ec3a3ed](https://github.com/archestra-ai/OpenAPPA/commit/ec3a3ed21616fa7c5fb584cce50a6cfbb4cd70f1))
* bump rusqlite from 0.41.1 to 0.43.0 ([4d72984](https://github.com/archestra-ai/OpenAPPA/commit/4d729846cd42ce0b804ef1983c4d57c5b71c125e))
* bump the bun-dependencies group across 2 directories with 5 updates ([#1052](https://github.com/archestra-ai/OpenAPPA/issues/1052)) ([4bfb82d](https://github.com/archestra-ai/OpenAPPA/commit/4bfb82dab5cc7560d1f2de6faa2fd724590e07c3))
* bump the rust-dependencies group with 6 updates ([#1041](https://github.com/archestra-ai/OpenAPPA/issues/1041)) ([0c2afcb](https://github.com/archestra-ai/OpenAPPA/commit/0c2afcbd36803955d77caecdf56c520f629f5abd))
* update coupled Rig crates to 0.47.1 ([#1045](https://github.com/archestra-ai/OpenAPPA/issues/1045)) ([6477e53](https://github.com/archestra-ai/OpenAPPA/commit/6477e534b91c70d2df1b7be709b99b2cc7ea49f3))


### Miscellaneous Chores

* **deps:** bump aiohttp, anyio, certifi, urllib3, zlib and ca-certificates in appa-kagent-adk ([#1040](https://github.com/archestra-ai/OpenAPPA/issues/1040)) ([fa7a634](https://github.com/archestra-ai/OpenAPPA/commit/fa7a634090bfd8eb806f0008f5ce4402fd918203))
* **deps:** bump semver from 3.0.4 to 3.1.3 in /bench/agentthreatbench ([#1055](https://github.com/archestra-ai/OpenAPPA/issues/1055)) ([60b4895](https://github.com/archestra-ai/OpenAPPA/commit/60b48950c311c013911c1a75f7e2d00e479fb380))
* **vex:** rewrite package URLs without arch and distro so statements cover arm64 ([#1054](https://github.com/archestra-ai/OpenAPPA/issues/1054)) ([8d38cbf](https://github.com/archestra-ai/OpenAPPA/commit/8d38cbfdcd3141b34c6744e6becea1ba52b2f65b))
* **vex:** triage vulnerabilities of v0.47.0 ([#1015](https://github.com/archestra-ai/OpenAPPA/issues/1015)) ([ba14177](https://github.com/archestra-ai/OpenAPPA/commit/ba1417723bd89447bbdff18066ef1587a336d69e))
* **vex:** triage vulnerabilities of v0.48.0 ([#1038](https://github.com/archestra-ai/OpenAPPA/issues/1038)) ([1d655d1](https://github.com/archestra-ai/OpenAPPA/commit/1d655d17ccce01d64f34885f2333b29accc1aa59))
* **vex:** triage vulnerabilities of v0.48.0 ([#1039](https://github.com/archestra-ai/OpenAPPA/issues/1039)) ([629ce53](https://github.com/archestra-ai/OpenAPPA/commit/629ce535d1e8a0d2314ef9d7ecc5b96be0849db1))

## [0.48.0](https://github.com/archestra-ai/OpenAPPA/compare/v0.47.0...v0.48.0) (2026-11-26)


### ⚠ BREAKING CHANGES

* **runtime:** hook decisions DenyCall, Block and ReplaceOutput carry typed `outcomes`, Refuse and RemedyOutcome::NoAnswer carry `retry`, and SessionStart carries `settings`. A tool call whose annotator gives no answer is now a `deny_call` deciding on `missing_fact` (HTTP 200) instead of a `refuse` with `annotation_refused` (409). The Python binding (appa-agent-python-v10) adds deciding/outcomes/retry and an `unsettled` report kind, and no longer raises AppaError on annotator failure.

### Features

* **batteries:** xmemory rules for memberships, API keys, schema checks and the context pack ([#1019](https://github.com/archestra-ai/OpenAPPA/issues/1019)) ([b44e162](https://github.com/archestra-ai/OpenAPPA/commit/b44e162def3e99795dfb60c1b6d63508e9eecab3))
* **runtime:** add annotator no-answer fallback ([#568](https://github.com/archestra-ai/OpenAPPA/issues/568)) ([7524c1e](https://github.com/archestra-ai/OpenAPPA/commit/7524c1e86cc9f13c375d712d2cd09eb120f1d50c))
* **runtime:** typed refusal outcomes and per-family enforcement lines ([#1027](https://github.com/archestra-ai/OpenAPPA/issues/1027)) ([891112b](https://github.com/archestra-ai/OpenAPPA/commit/891112b2cd184ed259e94cb0c8e2d28fb4535e76))


### Bug Fixes

* **ci:** close Archestra update PRs that a newer manual pin already contains ([#1028](https://github.com/archestra-ai/OpenAPPA/issues/1028)) ([25bf109](https://github.com/archestra-ai/OpenAPPA/commit/25bf1097473f3fd432dcc64b57a332367c9d9d81))
* **ci:** skip DHI-backed image builds on fork pull requests ([#1026](https://github.com/archestra-ai/OpenAPPA/issues/1026)) ([03d6a0d](https://github.com/archestra-ai/OpenAPPA/commit/03d6a0d617ee0137bb0d63bbe291df1b5fae329b))
* **config:** define the [externals] limit defaults once and say what each bounds ([#916](https://github.com/archestra-ai/OpenAPPA/issues/916)) ([d20b500](https://github.com/archestra-ai/OpenAPPA/commit/d20b500badce09380a56df7514599fd1aafb9475))
* **engine:** withhold a result whose bound sanitizer a later revision no longer applies ([#1018](https://github.com/archestra-ai/OpenAPPA/issues/1018)) ([e10cbe1](https://github.com/archestra-ai/OpenAPPA/commit/e10cbe145905550bbd5a133201ce55fca952680a))
* **eventlog,runtime:** bound memory on large encrypted ledgers with reader-scoped cache, streaming reads, and lazy bodies ([#1030](https://github.com/archestra-ai/OpenAPPA/issues/1030)) ([b108b15](https://github.com/archestra-ai/OpenAPPA/commit/b108b158509a2a79344cdf3fa7bbaf4832eefc4c))
* **runtime:** a resumed-back launch runs its first family; installs are serialized through the swap ([#995](https://github.com/archestra-ai/OpenAPPA/issues/995)) ([fead64b](https://github.com/archestra-ai/OpenAPPA/commit/fead64b448612de634db0a638006b3361b424d1b))
* **runtime:** close secret-redaction gaps — escaped quotes, credential keys, unwritten tool names ([#996](https://github.com/archestra-ai/OpenAPPA/issues/996)) ([0241227](https://github.com/archestra-ai/OpenAPPA/commit/024122799e55f02745afeb035c77da1f85071144))
* **runtime:** consult lifecycle — no child after settle, bounded error-body reads, permit cutoff, loopback caps ([#997](https://github.com/archestra-ai/OpenAPPA/issues/997)) ([bbb42c9](https://github.com/archestra-ai/OpenAPPA/commit/bbb42c9269f3086725cfddf5d2d54ff8e208f122))
* **runtime:** refuse binding an ended child as ended, not as an engine fault ([#1017](https://github.com/archestra-ai/OpenAPPA/issues/1017)) ([b8327b7](https://github.com/archestra-ai/OpenAPPA/commit/b8327b72594115c23de5244b97f17cb12be97708))
* **runtime:** word the deferral notice as a routine review and say what to tell the person ([#1016](https://github.com/archestra-ai/OpenAPPA/issues/1016)) ([d3e63d1](https://github.com/archestra-ai/OpenAPPA/commit/d3e63d121917c5c029ab569b5f73a6de44350cbb))


### Dependencies

* bump actions/setup-go from 7.0.0 to 7.1.0 ([#1020](https://github.com/archestra-ai/OpenAPPA/issues/1020)) ([65f1f21](https://github.com/archestra-ai/OpenAPPA/commit/65f1f2183ba31290d8d206199916510839e16187))
* bump archestra-ai/.github from 1.13.6 to 1.31.1 ([#1021](https://github.com/archestra-ai/OpenAPPA/issues/1021)) ([bf3cd21](https://github.com/archestra-ai/OpenAPPA/commit/bf3cd212b3b19c39d37571c758b2935edd02517e))
* bump docker/setup-buildx-action from 4.4.0 to 4.4.1 ([#1022](https://github.com/archestra-ai/OpenAPPA/issues/1022)) ([7b3822b](https://github.com/archestra-ai/OpenAPPA/commit/7b3822b7ce862107820b8eb2b05559ea6c124212))
* bump GenAI and OpenTelemetry HTTP instrumentation ([#874](https://github.com/archestra-ai/OpenAPPA/issues/874)) ([f7ae9d5](https://github.com/archestra-ai/OpenAPPA/commit/f7ae9d575aef32859ee1c8ab44baf93128e3ee53))
* bump the rust-dependencies group across 1 directory with 8 updates ([#1024](https://github.com/archestra-ai/OpenAPPA/issues/1024)) ([462990c](https://github.com/archestra-ai/OpenAPPA/commit/462990c0ee540aaed3f32cd62724ffe261564c1c))

## [0.47.0](https://github.com/archestra-ai/OpenAPPA/compare/v0.46.1...v0.47.0) (2026-11-21)


### Features

* **images:** use hardened bases for published runtimes ([#1009](https://github.com/archestra-ai/OpenAPPA/issues/1009)) ([bb0f63b](https://github.com/archestra-ai/OpenAPPA/commit/bb0f63b9af8542c3cd27fc89757bfc882db25ba5))
* **kagent:** use hardened static base for Go runtime ([#1007](https://github.com/archestra-ai/OpenAPPA/issues/1007)) ([0745ac8](https://github.com/archestra-ai/OpenAPPA/commit/0745ac83ed2915305c9b9b09b7fc0d2fdda0c3fe))


### Dependencies

* upgrade Rig core and agent to 0.46 ([#879](https://github.com/archestra-ai/OpenAPPA/issues/879)) ([0df2691](https://github.com/archestra-ai/OpenAPPA/commit/0df2691e6f8ad2d8cf5d585c44fcf5700ff508f8))

## [0.46.1](https://github.com/archestra-ai/OpenAPPA/compare/v0.46.0...v0.46.1) (2026-11-21)


### Bug Fixes

* **images:** run appa-demo-tools as a non-root user ([#1001](https://github.com/archestra-ai/OpenAPPA/issues/1001)) ([68dce5b](https://github.com/archestra-ai/OpenAPPA/commit/68dce5b9e46d455da29f40cda10ef352b79c235b))
* **release:** run the release publisher's fixed malware scan ([#1003](https://github.com/archestra-ai/OpenAPPA/issues/1003)) ([31bd783](https://github.com/archestra-ai/OpenAPPA/commit/31bd78354664b419b00cd2670599533dace92922))

## [0.46.0](https://github.com/archestra-ai/OpenAPPA/compare/v0.45.0...v0.46.0) (2026-11-20)


### ⚠ BREAKING CHANGES

* **runtime:** RemedyRefusal has a new ApprovalPending variant.

### Features

* **appa-agent:** name a block's offers as data and pin the offer-line contract ([#971](https://github.com/archestra-ai/OpenAPPA/issues/971)) ([8d9a620](https://github.com/archestra-ai/OpenAPPA/commit/8d9a6203131493e380c9e166203ea384efbd9919))


### Bug Fixes

* **batteries:** keep the parked store when it cannot be restored ([#980](https://github.com/archestra-ai/OpenAPPA/issues/980)) ([9012e5a](https://github.com/archestra-ai/OpenAPPA/commit/9012e5a3eab615d52ff3de7b7c2ab046b70e7072))
* **config:** refuse a duplicate included sanitizer before leaving out unbound ones ([#979](https://github.com/archestra-ai/OpenAPPA/issues/979)) ([42dbc24](https://github.com/archestra-ai/OpenAPPA/commit/42dbc24a8ec6316c60a28e50086816f040227ce4))
* **config:** runtime config sweep — deployment refusal field name, include at the filesystem root, section docs ([#973](https://github.com/archestra-ai/OpenAPPA/issues/973)) ([7862003](https://github.com/archestra-ai/OpenAPPA/commit/786200363a101e8c8bdd8ea771ab0db80c150a84))
* **hooks:** a turn-end hook does not block when its event cannot be read ([#977](https://github.com/archestra-ai/OpenAPPA/issues/977)) ([f7098ef](https://github.com/archestra-ai/OpenAPPA/commit/f7098ef928babb2a459203c7e30d6d65c2c90a20))
* **hooks:** fail closed on an unreadable event, an empty call id, and a closed stderr ([#987](https://github.com/archestra-ai/OpenAPPA/issues/987)) ([6ec3f57](https://github.com/archestra-ai/OpenAPPA/commit/6ec3f57b8a7af944e1a248e36fb3126c9b678e57))
* **images:** appa-kagent-adk on CPython 3.13.18 with fixed curl and brotli ([#999](https://github.com/archestra-ai/OpenAPPA/issues/999)) ([b576e5a](https://github.com/archestra-ai/OpenAPPA/commit/b576e5ab81962e25003daf97ddafe12d990bb4df))
* **init:** install and removal hygiene across init, OpenCode, amp-proxy, and appa-package ([#983](https://github.com/archestra-ai/OpenAPPA/issues/983)) ([beff928](https://github.com/archestra-ai/OpenAPPA/commit/beff928f004630dd9399dec229a08289f4160297))
* **init:** uninstall keeps hook containers that were empty before it ([#976](https://github.com/archestra-ai/OpenAPPA/issues/976)) ([ceff423](https://github.com/archestra-ai/OpenAPPA/commit/ceff42335b32566339330c7b814745b0fcd4556f))
* **runtime:** a deny decides a remedy plan in any order; an exact peer-read retry replays its receipt ([#992](https://github.com/archestra-ai/OpenAPPA/issues/992)) ([0aaa68b](https://github.com/archestra-ai/OpenAPPA/commit/0aaa68b5133bdf57bc6eea934499c97a9fb0e1f2))
* **runtime:** a dropped recorder task frees its family; a held spawn wakes only on its own family ([#994](https://github.com/archestra-ai/OpenAPPA/issues/994)) ([074ca6f](https://github.com/archestra-ai/OpenAPPA/commit/074ca6f6562b19bd6ebf54a7572b4ca90be36a6f))
* **runtime:** a judged host write outrun by publishes refuses as PolicyMoved ([#975](https://github.com/archestra-ai/OpenAPPA/issues/975)) ([69cc59e](https://github.com/archestra-ai/OpenAPPA/commit/69cc59ea243782bfa00e963981e4ff857a6006d2))
* **runtime:** a signal-killed claude consult fails in transport, not as status 0 ([#984](https://github.com/archestra-ai/OpenAPPA/issues/984)) ([de87e44](https://github.com/archestra-ai/OpenAPPA/commit/de87e44c6595f1899ee0b80aff9fef45bae774ef))
* **runtime:** annotate stops at a failed write, refuse --repeat 0, reserve the archestra module name ([#985](https://github.com/archestra-ai/OpenAPPA/issues/985)) ([4947907](https://github.com/archestra-ai/OpenAPPA/commit/4947907dd22b8fb9ddc0806f0c183cbdcee1458e))
* **runtime:** archestra transport takes no refusal detail from a body cut short ([#974](https://github.com/archestra-ai/OpenAPPA/issues/974)) ([8c116a0](https://github.com/archestra-ai/OpenAPPA/commit/8c116a00be12f0470bf177ee68de3cc07aac65f5))
* **runtime:** bound the preload self-test, skip FIFOs in the agent scan, refuse a selector on *, and harden replay ([#990](https://github.com/archestra-ai/OpenAPPA/issues/990)) ([394cd22](https://github.com/archestra-ai/OpenAPPA/commit/394cd22ec99fcc4bd5ae325dcd6999e6cd105e31))
* **runtime:** installation hardening — finish interrupted switches, pin git to the checkout, hash-then-extract, no-follow batteries ([#993](https://github.com/archestra-ai/OpenAPPA/issues/993)) ([6ed628a](https://github.com/archestra-ai/OpenAPPA/commit/6ed628a8bebfecbfefdcd82cc16e3373863ef776))
* **runtime:** jev retries a 429 after the retry backoff ([#989](https://github.com/archestra-ai/OpenAPPA/issues/989)) ([d096196](https://github.com/archestra-ai/OpenAPPA/commit/d096196e52465179e43cb67c2ef000618fa56c99))
* **runtime:** record a failed spawn as failed, refuse an empty call id and a root's child stop before writing ([#982](https://github.com/archestra-ai/OpenAPPA/issues/982)) ([d726021](https://github.com/archestra-ai/OpenAPPA/commit/d7260212bd5e780decae25dcbb3c16fb30a31c66))
* **runtime:** refuse a failed stock approve, finish the 8th consult batch, answer a lost child open as AlreadyOpen ([#991](https://github.com/archestra-ai/OpenAPPA/issues/991)) ([7d329ad](https://github.com/archestra-ai/OpenAPPA/commit/7d329ad0fc2bf6d232c782fcd3a1f7a437a774ce))
* **runtime:** take no archestra refusal detail from a body cut short ([8c116a0](https://github.com/archestra-ai/OpenAPPA/commit/8c116a00be12f0470bf177ee68de3cc07aac65f5))
* **yell:** classify context-provider consults and make the report docs true ([#986](https://github.com/archestra-ai/OpenAPPA/issues/986)) ([1819495](https://github.com/archestra-ai/OpenAPPA/commit/1819495849383badf0975e4a14d181e10d1b6ac4))
* **yell:** keep the release on a foreign request and answer no on closed stdin ([#981](https://github.com/archestra-ai/OpenAPPA/issues/981)) ([751e5ea](https://github.com/archestra-ai/OpenAPPA/commit/751e5ea2c9e659d1ec55ce5ed504d736c2addd50))


### Code Refactoring

* **runtime:** drop the remedy replay no caller can reach and make the api and engine docs true ([#988](https://github.com/archestra-ai/OpenAPPA/issues/988)) ([388adfc](https://github.com/archestra-ai/OpenAPPA/commit/388adfcc94f4e42afb4608df9551ec0bc89c5345))

## [0.45.0](https://github.com/archestra-ai/OpenAPPA/compare/v0.44.0...v0.45.0) (2026-11-20)


### Features

* **amp:** confine an orb's shell, files and egress through APPA ([#956](https://github.com/archestra-ai/OpenAPPA/issues/956)) ([5586115](https://github.com/archestra-ai/OpenAPPA/commit/5586115725d57b0e6186f5930e5ca98b517c2d88))
* **appa-guide:** teach newcomers APPA while setting it up ([#942](https://github.com/archestra-ai/OpenAPPA/issues/942)) ([161ddc1](https://github.com/archestra-ai/OpenAPPA/commit/161ddc1607733d7ad9ca687e1ab372c22d969e91))
* **archestra:** rule the MCP server rules tools ([#965](https://github.com/archestra-ai/OpenAPPA/issues/965)) ([b8d63cd](https://github.com/archestra-ai/OpenAPPA/commit/b8d63cdded690af45b87393d33de8e7c472f939a))
* **engine:** defer a subagent's return to the parent's decision at its stop ([#960](https://github.com/archestra-ai/OpenAPPA/issues/960)) ([077c37e](https://github.com/archestra-ai/OpenAPPA/commit/077c37e298b36d89cb594fc7c02253278942e49b))
* **opencode:** appa plugin install opencode installs srt ([#968](https://github.com/archestra-ai/OpenAPPA/issues/968)) ([396864a](https://github.com/archestra-ai/OpenAPPA/commit/396864a4d7cde3f3c82de22cfd621fd745d3ae87))
* **opencode:** sandboxed appa_safebash routed through the file-tracker battery ([#959](https://github.com/archestra-ai/OpenAPPA/issues/959)) ([03fefec](https://github.com/archestra-ai/OpenAPPA/commit/03fefecf89d71fa01f837b5c077f916a1ea3cc9b))
* **runtime:** let a spawn proposal carry its return declaration ([#947](https://github.com/archestra-ai/OpenAPPA/issues/947)) ([1a2326e](https://github.com/archestra-ai/OpenAPPA/commit/1a2326ed0c8d0574f65e28b75c253a3299a44d15))


### Bug Fixes

* **bench:** fail a sanitizer run whose provider never answered, and check the bench in CI ([7daac2d](https://github.com/archestra-ai/OpenAPPA/commit/7daac2dd29622113b6e7ae36494ae78633d84b0b))
* **bench:** fail sanitizer runs whose provider never answered, and check the bench in CI ([#941](https://github.com/archestra-ai/OpenAPPA/issues/941)) ([7daac2d](https://github.com/archestra-ai/OpenAPPA/commit/7daac2dd29622113b6e7ae36494ae78633d84b0b))
* **claude-code:** drop the empty BROKEN_RELEASES list ([#961](https://github.com/archestra-ai/OpenAPPA/issues/961)) ([aacc9bc](https://github.com/archestra-ai/OpenAPPA/commit/aacc9bcc487b9cab3564fc37247d573d81ceafb5))
* **claude-code:** keep protected sessions' shell working across Claude Code updates ([#946](https://github.com/archestra-ai/OpenAPPA/issues/946)) ([b280bed](https://github.com/archestra-ai/OpenAPPA/commit/b280bed9083031a4bae4aedb9ee7d96e563faa8d))
* **coding:** keep the label on env templates and code named for credentials ([#944](https://github.com/archestra-ai/OpenAPPA/issues/944)) ([573369c](https://github.com/archestra-ai/OpenAPPA/commit/573369ca99dc21b37da7f27080887f328397c439))
* **images:** Python 3.13.18, Go 1.26.11 and golang.org/x/net v0.62.0 ([#967](https://github.com/archestra-ai/OpenAPPA/issues/967)) ([b2a6b9e](https://github.com/archestra-ai/OpenAPPA/commit/b2a6b9e6458e60a9954b3b94af7e92bad1a7761d))
* **runtime:** pass Rust 1.100 lints ([#945](https://github.com/archestra-ai/OpenAPPA/issues/945)) ([bbdd38b](https://github.com/archestra-ai/OpenAPPA/commit/bbdd38be3bf4601c6c2d785c0a62480dae7a5384))
* **runtime:** release a declaring spawn unmarked when the deployment does not control context ([#948](https://github.com/archestra-ai/OpenAPPA/issues/948)) ([a722b9e](https://github.com/archestra-ai/OpenAPPA/commit/a722b9ec774e6e9c8c97d1c0ae06bda4a7e4614a))


### Dependencies

* bump archestra-ai/.github/.github/workflows/release-please.yml from 1.17.0 to 1.25.2 ([#950](https://github.com/archestra-ai/OpenAPPA/issues/950)) ([108facb](https://github.com/archestra-ai/OpenAPPA/commit/108facbb3cb30abe2eec6d20bf68df04f08cd9cf))
* bump archestra-ai/.github/actions/cargo-release-age from 1.13.6 to 1.25.2 ([#951](https://github.com/archestra-ai/OpenAPPA/issues/951)) ([bdeb1ba](https://github.com/archestra-ai/OpenAPPA/commit/bdeb1ba5e2145ec131623d0c6713f74af9d2e299))
* bump archestra-ai/.github/actions/github-app-token from 1.13.6 to 1.25.2 ([#953](https://github.com/archestra-ai/OpenAPPA/issues/953)) ([3d5f0ba](https://github.com/archestra-ai/OpenAPPA/commit/3d5f0bac405cdb9cd3b789a65ff96c71e23bafc2))
* bump archestra-ai/.github/actions/google-auth from 1.13.6 to 1.25.2 ([#952](https://github.com/archestra-ai/OpenAPPA/issues/952)) ([6a713f4](https://github.com/archestra-ai/OpenAPPA/commit/6a713f44c491ede6df1a7add8bfae55366540ba9))
* bump jsonschema from 0.60.2 to 0.61.1 ([#935](https://github.com/archestra-ai/OpenAPPA/issues/935)) ([103ba6e](https://github.com/archestra-ai/OpenAPPA/commit/103ba6ef82fbbf4172fb6330be03130a022f176e))
* bump next from 16.4.3 to 16.4.5 in /website ([#927](https://github.com/archestra-ai/OpenAPPA/issues/927)) ([827c263](https://github.com/archestra-ai/OpenAPPA/commit/827c263b98324aebe94c2e947ebd7c860bea038a))
* bump the bun-dependencies group across 2 directories with 6 updates ([#933](https://github.com/archestra-ai/OpenAPPA/issues/933)) ([2dcd085](https://github.com/archestra-ai/OpenAPPA/commit/2dcd0858f6b09bb8cf20bc74f5d51e0e3b522405))
* bump the OpenCode group across 2 directories with 4 updates ([#954](https://github.com/archestra-ai/OpenAPPA/issues/954)) ([6eec04c](https://github.com/archestra-ai/OpenAPPA/commit/6eec04ce3f2151e619b25b37c166f69a13f3b839))


### Miscellaneous Chores

* **vex:** triage critical vulnerabilities of v0.44.0 ([812de54](https://github.com/archestra-ai/OpenAPPA/commit/812de54605f063edf3156ea4597050adda1a8db7))
* **vex:** triage vulnerabilities of v0.44.0 ([#964](https://github.com/archestra-ai/OpenAPPA/issues/964)) ([812de54](https://github.com/archestra-ai/OpenAPPA/commit/812de54605f063edf3156ea4597050adda1a8db7))

## [0.44.0](https://github.com/archestra-ai/OpenAPPA/compare/v0.43.1...v0.44.0) (2026-11-18)


### Features

* **archestra:** rule the tuner tools ([#926](https://github.com/archestra-ai/OpenAPPA/issues/926)) ([050cb04](https://github.com/archestra-ai/OpenAPPA/commit/050cb04a2cee8079d41a8e816e2f801b3f3c692c))
* **runtime:** hold a stop while a call it did not answer is still running ([#936](https://github.com/archestra-ai/OpenAPPA/issues/936)) ([60ce02b](https://github.com/archestra-ai/OpenAPPA/commit/60ce02b60fbf4c72c9727519d3b8532954722939))


### Bug Fixes

* **annotators:** evaluate complete shell commands ([#940](https://github.com/archestra-ai/OpenAPPA/issues/940)) ([7992773](https://github.com/archestra-ai/OpenAPPA/commit/79927732adfb5614c1eb77713de14dbbc92cfe07))
* **release:** attest each chart once, not again as a release file ([#924](https://github.com/archestra-ai/OpenAPPA/issues/924)) ([20079ae](https://github.com/archestra-ai/OpenAPPA/commit/20079ae4ae7537129847d9ce458ae5859eef9497))


### Performance Improvements

* **runtime:** reuse SQLite log snapshots and shorten cold starts ([#939](https://github.com/archestra-ai/OpenAPPA/issues/939)) ([b78efe2](https://github.com/archestra-ai/OpenAPPA/commit/b78efe299c862e85b38977b46c621c0afde868cc))


### Code Refactoring

* **runtime:** share the policy publication attempt ([#938](https://github.com/archestra-ai/OpenAPPA/issues/938)) ([7131d8f](https://github.com/archestra-ai/OpenAPPA/commit/7131d8fd8f9090877be1ad4fc61a469d261208db))

## [0.43.1](https://github.com/archestra-ai/OpenAPPA/compare/v0.43.0...v0.43.1) (2026-11-16)


### Dependencies

* bump helm/kind-action from 1.15.1 to 1.15.2 ([#869](https://github.com/archestra-ai/OpenAPPA/issues/869)) ([3bd4f8d](https://github.com/archestra-ai/OpenAPPA/commit/3bd4f8d28d2114a3930de31fdcd68f26c478dba6))

## [0.43.0](https://github.com/archestra-ai/OpenAPPA/compare/v0.42.0...v0.43.0) (2026-11-15)


### ⚠ BREAKING CHANGES

* **runtime:** RemedyRefusal has a new Unanswered variant, and the internal EventError::AnnotationRefused carries no_answer: Option<NoAnswerClass>.
* **runtime:** declare_return_ahead takes a RemedyAttempt, and execute_embedded_remedy_with_options takes an Option<RemedyAttempt>; an embedded declaration without one is refused as UnidentifiedDeclaration.

### Features

* **batteries:** LLM sanitizer maxxing in batteries ([#791](https://github.com/archestra-ai/OpenAPPA/issues/791)) ([ab8c93d](https://github.com/archestra-ai/OpenAPPA/commit/ab8c93dd547395c793985e31bb365950a15add20))
* **bench:** benchmark LLM sanitizers through the production consult path ([#762](https://github.com/archestra-ai/OpenAPPA/issues/762)) ([6787a25](https://github.com/archestra-ai/OpenAPPA/commit/6787a25e2862ad21e3092ba9eff53b3e0c86a185))
* **claude-code:** file tracking is its own battery ([#909](https://github.com/archestra-ai/OpenAPPA/issues/909)) ([88d3052](https://github.com/archestra-ai/OpenAPPA/commit/88d30522aef05bdd1cb69d295f077caf1bef4aff))
* **engine:** a selector pattern may list alternatives with `|` ([#900](https://github.com/archestra-ai/OpenAPPA/issues/900)) ([d9e5e51](https://github.com/archestra-ai/OpenAPPA/commit/d9e5e511b49aa185e20c0220dc160a71f22effd6))
* **opencode:** background subagents with checked delivery and collection ([#731](https://github.com/archestra-ai/OpenAPPA/issues/731)) ([662a5c2](https://github.com/archestra-ai/OpenAPPA/commit/662a5c223e3470d30d7039b0cf41dc5df108d981))
* **runtime:** add a typed scope to reviews ([#888](https://github.com/archestra-ai/OpenAPPA/issues/888)) ([a7431c9](https://github.com/archestra-ai/OpenAPPA/commit/a7431c9a26027d7b1248a3131809f31d61bd06a6))
* **runtime:** authority except_tags; apply and record stock approve plans at the block ([#889](https://github.com/archestra-ai/OpenAPPA/issues/889)) ([d13921f](https://github.com/archestra-ai/OpenAPPA/commit/d13921f5be24d2ce9760b6889720d7ca4a43b45d))
* **runtime:** document appa runtime annotate and default the [externals] limits ([#795](https://github.com/archestra-ai/OpenAPPA/issues/795)) ([19c1d3a](https://github.com/archestra-ai/OpenAPPA/commit/19c1d3ab5c023da67510eae7df13e54b1489f9ec))
* **runtime:** keep a return declared ahead in the family log ([#887](https://github.com/archestra-ai/OpenAPPA/issues/887)) ([69404d2](https://github.com/archestra-ai/OpenAPPA/commit/69404d2ac5b36a0d8988e4d2156e28eef314b876))
* **runtime:** refuse a remedy whose annotator gave no answer as Unanswered ([#890](https://github.com/archestra-ai/OpenAPPA/issues/890)) ([0fbd34a](https://github.com/archestra-ai/OpenAPPA/commit/0fbd34ac0434e917ae64421e02d35ddba67ec4ad))


### Bug Fixes

* **claude-code:** fix file tracking ([#905](https://github.com/archestra-ai/OpenAPPA/issues/905)) ([0301f3e](https://github.com/archestra-ai/OpenAPPA/commit/0301f3e6557dddce917cb853145b5428f5697c5f))
* **engine:** refuse numbers whose canonical form is an unsafe integer ([#891](https://github.com/archestra-ai/OpenAPPA/issues/891)) ([c62fe3a](https://github.com/archestra-ai/OpenAPPA/commit/c62fe3ae00590410770965bd73db2f091b728fc8))
* **engine:** replay a log written before held messages and forwards were recorded ([#897](https://github.com/archestra-ai/OpenAPPA/issues/897)) ([1a0b18a](https://github.com/archestra-ai/OpenAPPA/commit/1a0b18ac8a7e337dbb66c7c4b4b7c0af00024481))
* **eventlog:** verify stored policy bytes when reading a log ([#892](https://github.com/archestra-ai/OpenAPPA/issues/892)) ([9cacbb1](https://github.com/archestra-ai/OpenAPPA/commit/9cacbb1c37f07c8e88202c48b157b6eca832d16d))
* **file-tracker:** name the label that keeps a deleted file unwritable ([#911](https://github.com/archestra-ai/OpenAPPA/issues/911)) ([8e68e56](https://github.com/archestra-ai/OpenAPPA/commit/8e68e5630d1f3c4b4fe1725f3d0d64e4f1140bc5))
* **file-tracker:** take only Claude Code's own cwd file in native Bash ([#894](https://github.com/archestra-ai/OpenAPPA/issues/894)) ([520ea83](https://github.com/archestra-ai/OpenAPPA/commit/520ea83ef6da7af92489be233972c27c5eda63b4))
* **marketplace:** derive the catalog from the packages instead of committing it ([#898](https://github.com/archestra-ai/OpenAPPA/issues/898)) ([d616bab](https://github.com/archestra-ai/OpenAPPA/commit/d616babf37102d42da63e5395fe361b5d2246db5))
* **opencode:** take the setup guide from the binary instead of a packaged copy ([#901](https://github.com/archestra-ai/OpenAPPA/issues/901)) ([48d4d98](https://github.com/archestra-ai/OpenAPPA/commit/48d4d98aef770834b46c439ad075a3ac7efa190a))
* **runtime:** every command of a test deployment follows APPA_ENDPOINT ([#914](https://github.com/archestra-ai/OpenAPPA/issues/914)) ([a81b5c7](https://github.com/archestra-ai/OpenAPPA/commit/a81b5c7faeceb9cb6b9c219aba6e3b84e134cbf4))
* **runtime:** stop refusal text pointing at missing offers; refuse stale call offers as superseded ([#884](https://github.com/archestra-ai/OpenAPPA/issues/884)) ([21952f9](https://github.com/archestra-ai/OpenAPPA/commit/21952f93ed5fde3c55e2547f90148b6177078cca))
* **runtime:** terminal-safe review headline, private data dir, small fixes ([#893](https://github.com/archestra-ai/OpenAPPA/issues/893)) ([325a30d](https://github.com/archestra-ai/OpenAPPA/commit/325a30d8f73d7e68ad9f989a143674ee1e5215da))
* taubench manifest version, yell Slack escaping, kagent nil args ([#895](https://github.com/archestra-ai/OpenAPPA/issues/895)) ([dfb62e7](https://github.com/archestra-ai/OpenAPPA/commit/dfb62e7440de827a659229fd9b68dd06fd32ce14))
* **website:** keep next dev and next build from writing into the worktree ([#908](https://github.com/archestra-ai/OpenAPPA/issues/908)) ([e74d990](https://github.com/archestra-ai/OpenAPPA/commit/e74d9908460f9cdd408fb91693e8b107abd67793))


### Performance Improvements

* **build:** link the appa integration suites into one test binary ([#902](https://github.com/archestra-ai/OpenAPPA/issues/902)) ([de5a38b](https://github.com/archestra-ai/OpenAPPA/commit/de5a38bdea6f0c7d4ad231c99ee84705e3a14082))
* **build:** share compiled dependencies between cargo build and cargo test ([#912](https://github.com/archestra-ai/OpenAPPA/issues/912)) ([c912406](https://github.com/archestra-ai/OpenAPPA/commit/c9124066283c5e166e5717335edfe2c6e9cdc5a4))


### Documentation

* **bench:** index the archived sanitizer run battery-main ([#899](https://github.com/archestra-ai/OpenAPPA/issues/899)) ([185d5ea](https://github.com/archestra-ai/OpenAPPA/commit/185d5ea93f898067a54f851913d6c635358ff849))
* deslopifying the website ([#906](https://github.com/archestra-ai/OpenAPPA/issues/906)) ([4fab89e](https://github.com/archestra-ai/OpenAPPA/commit/4fab89e7ba2364cfbe1849730534068a0adb2fd1))
* match the contracts and coding agents pages to main ([#910](https://github.com/archestra-ai/OpenAPPA/issues/910)) ([c92835d](https://github.com/archestra-ai/OpenAPPA/commit/c92835dd3079e8e2e3b171b94bc2dae6293621c2))


### Dependencies

* bump @types/node from 22.20.1 to 25.9.9 in /website ([#882](https://github.com/archestra-ai/OpenAPPA/issues/882)) ([8b3a0cd](https://github.com/archestra-ai/OpenAPPA/commit/8b3a0cdef5fb2f1d347a770bd35d971f3f22d17d))
* bump archestra-ai/.github/actions/cargo-release-age from 1.13.0 to 1.13.6 ([#870](https://github.com/archestra-ai/OpenAPPA/issues/870)) ([d9b6fa6](https://github.com/archestra-ai/OpenAPPA/commit/d9b6fa60286496b26a31cdf7aec18a4585863fe7))
* bump archestra-ai/.github/actions/github-app-token from 1.13.0 to 1.13.6 ([#873](https://github.com/archestra-ai/OpenAPPA/issues/873)) ([7200409](https://github.com/archestra-ai/OpenAPPA/commit/7200409177d93c94ac3739d577a2b2bdaa82179c))
* bump archestra-ai/.github/actions/google-auth from 1.13.0 to 1.13.6 ([#871](https://github.com/archestra-ai/OpenAPPA/issues/871)) ([dc2ff94](https://github.com/archestra-ai/OpenAPPA/commit/dc2ff948f3737e64822db02a880402180e2780b2))
* bump archestra-ai/.github/actions/vercel-deploy from 1.13.0 to 1.13.6 ([#872](https://github.com/archestra-ai/OpenAPPA/issues/872)) ([c464ca1](https://github.com/archestra-ai/OpenAPPA/commit/c464ca1d3abe8d939241f41004e6fa9f2f1d5bfc))
* bump base64 from 0.22.1 to 0.23.1 ([#877](https://github.com/archestra-ai/OpenAPPA/issues/877)) ([534e522](https://github.com/archestra-ai/OpenAPPA/commit/534e522a33974d9e077eacec8b166dbe536087a8))
* bump typescript from 5.9.3 to 6.0.3 in /website ([#880](https://github.com/archestra-ai/OpenAPPA/issues/880)) ([3571d26](https://github.com/archestra-ai/OpenAPPA/commit/3571d2660edd4e3927f9519579db910f4b6f489d))
* bump zip from 9.2.2 to 9.3.0 in the rust-dependencies group across 1 directory ([#876](https://github.com/archestra-ai/OpenAPPA/issues/876)) ([6b97413](https://github.com/archestra-ai/OpenAPPA/commit/6b97413a914726c44b363364b9e5daee70fc1133))

## [0.42.0](https://github.com/archestra-ai/OpenAPPA/compare/v0.41.0...v0.42.0) (2026-11-10)


### Features

* **website:** /nfc starts the song and its video ([#864](https://github.com/archestra-ai/OpenAPPA/issues/864)) ([a8165ce](https://github.com/archestra-ai/OpenAPPA/commit/a8165ceba2d3f4aeee5d9cee11865fa4a713f414))
* **website:** offer KubeCon trinket visitors a demo booking ([#881](https://github.com/archestra-ai/OpenAPPA/issues/881)) ([446b278](https://github.com/archestra-ai/OpenAPPA/commit/446b27867f7023d7f5b20a43087d6bb5cb4329a5))
* **website:** record KubeCon trinket taps in PostHog ([#867](https://github.com/archestra-ai/OpenAPPA/issues/867)) ([398abce](https://github.com/archestra-ai/OpenAPPA/commit/398abced4ebf44345283878abc619f92bd8dd219))


### Bug Fixes

* **runtime:** end empty child turns under the recorded return contract ([#807](https://github.com/archestra-ai/OpenAPPA/issues/807)) ([dc0b1f5](https://github.com/archestra-ai/OpenAPPA/commit/dc0b1f59bd7b13305b153e26aaae92fd12871784))
* **website:** show the /nfc video on iOS when the browser refuses to play ([#866](https://github.com/archestra-ai/OpenAPPA/issues/866)) ([190134b](https://github.com/archestra-ai/OpenAPPA/commit/190134b59f60d61989d388a82ba6e2bb8a9059f6))
* **website:** show the default cookie notice to trinket visitors ([#868](https://github.com/archestra-ai/OpenAPPA/issues/868)) ([79983b0](https://github.com/archestra-ai/OpenAPPA/commit/79983b05d6ed25e967e0424512c677360c9d6f4c))

## [0.41.0](https://github.com/archestra-ai/OpenAPPA/compare/v0.40.1...v0.41.0) (2026-11-10)


### Features

* **runtime:** include every policy file in a folder with a glob entry ([#799](https://github.com/archestra-ai/OpenAPPA/issues/799)) ([ab3252e](https://github.com/archestra-ai/OpenAPPA/commit/ab3252e323eb645f8a119ca1c2b211a9546d67de))


### Bug Fixes

* **ci:** read the kagent A2A E2E key from Secret Manager, on dispatch from main only ([#863](https://github.com/archestra-ai/OpenAPPA/issues/863)) ([950cb34](https://github.com/archestra-ai/OpenAPPA/commit/950cb345ccc878059a2ae684ed9ecc0440b58026))
* **ci:** read the nightly canary's OpenRouter key from Secret Manager ([#862](https://github.com/archestra-ai/OpenAPPA/issues/862)) ([e5601b8](https://github.com/archestra-ai/OpenAPPA/commit/e5601b885231786c8c1f48fe34d3bbcb0c6f0370))
* **deps:** patch security alerts and retire obsolete workarounds ([#859](https://github.com/archestra-ai/OpenAPPA/issues/859)) ([61f403e](https://github.com/archestra-ai/OpenAPPA/commit/61f403e783d19821e6ae2cf7ed8a36c745c42503))
* **runtime:** name what a narrowing limits in plain review bullets ([#858](https://github.com/archestra-ai/OpenAPPA/issues/858)) ([5afd511](https://github.com/archestra-ai/OpenAPPA/commit/5afd511294e1b11e9b698f419c18f3a3c53b81be))

## [0.40.1](https://github.com/archestra-ai/OpenAPPA/compare/v0.40.0...v0.40.1) (2026-11-09)


### Bug Fixes

* **claude-code:** stop routing the default policy through the file-tracker ([#855](https://github.com/archestra-ai/OpenAPPA/issues/855)) ([9545d10](https://github.com/archestra-ai/OpenAPPA/commit/9545d101189b1c0c0fb9e4c22f91ba88fd4217a6))


### Documentation

* **claude-code:** state what a protected session depends on ([#856](https://github.com/archestra-ai/OpenAPPA/issues/856)) ([492694d](https://github.com/archestra-ai/OpenAPPA/commit/492694dc9a05947cd428a05f01b0a69fa72f7016))

## [0.40.0](https://github.com/archestra-ai/OpenAPPA/compare/v0.39.1...v0.40.0) (2026-11-08)


### Features

* **archestra:** label the LLM log tools ([#852](https://github.com/archestra-ai/OpenAPPA/issues/852)) ([c57383a](https://github.com/archestra-ai/OpenAPPA/commit/c57383a70b76ada557747db22ea2bf0a2c7cc575))


### Bug Fixes

* **ci:** run the publish jobs in the existing-release modes ([#853](https://github.com/archestra-ai/OpenAPPA/issues/853)) ([acb9853](https://github.com/archestra-ai/OpenAPPA/commit/acb9853b01851b72701506bc53fe207abc9f51ba))

## [0.39.1](https://github.com/archestra-ai/OpenAPPA/compare/v0.39.0...v0.39.1) (2026-11-08)


### Bug Fixes

* **ci:** pass the Archestra updater key to the called update workflow ([#847](https://github.com/archestra-ai/OpenAPPA/issues/847)) ([92338b0](https://github.com/archestra-ai/OpenAPPA/commit/92338b05aca74955e6027c609084d1ab1404706a))

## [0.39.0](https://github.com/archestra-ai/OpenAPPA/compare/v0.38.1...v0.39.0) (2026-11-08)


### ⚠ BREAKING CHANGES

* **engine:** `[file_tracking]`, the appa_*_file MCP tools, `--file-process-backend`, `appa files`, `appa claude-files` and `appa file-mcp` are removed.

### Features

* **engine:** Recorders in APPA, starting with Claude Code ([#790](https://github.com/archestra-ai/OpenAPPA/issues/790)) ([8ce5d78](https://github.com/archestra-ai/OpenAPPA/commit/8ce5d78c3f75921d66d9896776e95a93940016aa))
* **install:** verify build provenance with gh when it is signed in ([b2d3046](https://github.com/archestra-ai/OpenAPPA/commit/b2d30465f729341a3c41cea4dab23810e785970b))
* **kagent:** pull each release's images from the registry it was published to ([b2d3046](https://github.com/archestra-ai/OpenAPPA/commit/b2d30465f729341a3c41cea4dab23810e785970b))
* **release:** publish images to ghcr.io/archestra-ai and charts to ghcr.io/archestra-ai/charts; releases through v0.38.1 stay in Artifact Registry appa-public ([b2d3046](https://github.com/archestra-ai/OpenAPPA/commit/b2d30465f729341a3c41cea4dab23810e785970b))
* **runtime:** add context-provider and deployment hints to annotator prompts ([#773](https://github.com/archestra-ai/OpenAPPA/issues/773)) ([8885b5c](https://github.com/archestra-ai/OpenAPPA/commit/8885b5c749db7284f7570696c53ee9fbdd334be4))


### Bug Fixes

* **archestra:** require an internal audience for credential link declarations ([#798](https://github.com/archestra-ai/OpenAPPA/issues/798)) ([c4462b8](https://github.com/archestra-ai/OpenAPPA/commit/c4462b8e554faff03b4c030e40e4fdf2d33f96c3))
* **batteries:** label every Archestra built-in tool ([#789](https://github.com/archestra-ai/OpenAPPA/issues/789)) ([a5d5be0](https://github.com/archestra-ai/OpenAPPA/commit/a5d5be01bdabba8ce194c4b9631d9a1c37575c5c))
* **batteries:** treat Claude Code SendMessage and RemoteTrigger as internal sinks ([#787](https://github.com/archestra-ai/OpenAPPA/issues/787)) ([c77025f](https://github.com/archestra-ai/OpenAPPA/commit/c77025f0373af360c29ef5b3cb754197e9d5d57e))
* **coding:** match a dotenv file in the shell credential floor as a path, not a substring ([#785](https://github.com/archestra-ai/OpenAPPA/issues/785)) ([1f7df9c](https://github.com/archestra-ai/OpenAPPA/commit/1f7df9c12204a9b5d344213b0a707f9d4c1328fb))
* **coding:** match credential files and dotenv modes as path tokens; offer a lower-trust return floor ([#803](https://github.com/archestra-ai/OpenAPPA/issues/803)) ([14cafea](https://github.com/archestra-ai/OpenAPPA/commit/14cafea4e871470e10d6bc94f768ec2513490c63))
* **deps:** bump taubench aiohttp, certifi and filelock ([ff7c2f2](https://github.com/archestra-ai/OpenAPPA/commit/ff7c2f2e58c615ad203180d48604b98c6ba182c5))
* **deps:** bump website shadcn to drop vulnerable zod 3 ([#835](https://github.com/archestra-ai/OpenAPPA/issues/835)) ([1086a64](https://github.com/archestra-ai/OpenAPPA/commit/1086a646682148f1a4839f2f88712e2364b1f28a))
* **deps:** bump website shadcn to drop zod 3 ([1086a64](https://github.com/archestra-ai/OpenAPPA/commit/1086a646682148f1a4839f2f88712e2364b1f28a))
* **deps:** patch high-severity advisories in bench lockfiles ([#834](https://github.com/archestra-ai/OpenAPPA/issues/834)) ([8a67fc0](https://github.com/archestra-ai/OpenAPPA/commit/8a67fc07bde1f3d2f4a942683db03bf5af113628))
* **deps:** patch high-severity advisories in website, kagent and appa-yell ([#831](https://github.com/archestra-ai/OpenAPPA/issues/831)) ([914aa9f](https://github.com/archestra-ai/OpenAPPA/commit/914aa9f8c56d8aff652526d8040b07efb6cea9db))
* **deps:** patch taubench aiohttp, certifi and filelock advisories ([#836](https://github.com/archestra-ai/OpenAPPA/issues/836)) ([ff7c2f2](https://github.com/archestra-ai/OpenAPPA/commit/ff7c2f2e58c615ad203180d48604b98c6ba182c5))
* **engine:** say that a narrowing's impact leaves per-call labeled tools unjudged ([#784](https://github.com/archestra-ai/OpenAPPA/issues/784)) ([8a4762b](https://github.com/archestra-ai/OpenAPPA/commit/8a4762b78cb39bf9f2e5edf20e2d798887f9e38f))
* **github:** follow subshells, conditions and wrappers in the context provider ([#771](https://github.com/archestra-ai/OpenAPPA/issues/771)) ([5ab9b43](https://github.com/archestra-ai/OpenAPPA/commit/5ab9b4363d461cc0afaf7ae312ce083327f84b18))
* **github:** follow token overrides, unmoving git config, and unread variables in the context provider ([#775](https://github.com/archestra-ai/OpenAPPA/issues/775)) ([fc46b12](https://github.com/archestra-ai/OpenAPPA/commit/fc46b128babfeaf0f29e288d326ae3d3db12627e))
* **google-workspace:** use Google Drive sharing settings for audience resolution ([#750](https://github.com/archestra-ai/OpenAPPA/issues/750)) ([73f7fba](https://github.com/archestra-ai/OpenAPPA/commit/73f7fba77651a9fc20ced57ec09b2564a03446c5))
* **kagent:** describe the demo restart tool's name argument ([#796](https://github.com/archestra-ai/OpenAPPA/issues/796)) ([f90b8ba](https://github.com/archestra-ai/OpenAPPA/commit/f90b8ba769d4f627266f69bae6100afa6ba5c0ca))
* **kagent:** select the narrowing remedy by its current wording in marketplace acceptance ([#794](https://github.com/archestra-ai/OpenAPPA/issues/794)) ([5f1c06b](https://github.com/archestra-ai/OpenAPPA/commit/5f1c06b8109465d3187ba53785a0007a86146805))
* **label-guide:** keep the project's own toolchain releases out of the trust gate ([#788](https://github.com/archestra-ai/OpenAPPA/issues/788)) ([777b332](https://github.com/archestra-ai/OpenAPPA/commit/777b3327b6617e1ff484e7f6f51a12b9c8a461ad))
* **runtime:** a runtime started inside a Claude Code session keeps the user's Claude login ([#801](https://github.com/archestra-ai/OpenAPPA/issues/801)) ([61b59b0](https://github.com/archestra-ai/OpenAPPA/commit/61b59b0ba399a027e2d4e8732b45711adb4716ee))
* **runtime:** admit a peer read under unscoped output sanitizers ([#786](https://github.com/archestra-ai/OpenAPPA/issues/786)) ([ee33806](https://github.com/archestra-ai/OpenAPPA/commit/ee338061f176055967889d6685448457c01c3d60))
* **runtime:** carry a url or command external's refusal reason ([#770](https://github.com/archestra-ai/OpenAPPA/issues/770)) ([8cb36f4](https://github.com/archestra-ai/OpenAPPA/commit/8cb36f4866cd685eb14d18ff7e7f69720ad9f119))
* **runtime:** claude temperature bug ([#802](https://github.com/archestra-ai/OpenAPPA/issues/802)) ([45e700a](https://github.com/archestra-ai/OpenAPPA/commit/45e700a524335a1425b98d84ae3dbb8c3d3728b5))
* **runtime:** drop only the largest context answers past jev's cap ([#769](https://github.com/archestra-ai/OpenAPPA/issues/769)) ([30f606a](https://github.com/archestra-ai/OpenAPPA/commit/30f606a34b4c271e5c638771847e2ea384236e51))
* **runtime:** judge manifest writes and selected images by provenance, and reuse identical claude-code annotations ([#782](https://github.com/archestra-ai/OpenAPPA/issues/782)) ([4be942a](https://github.com/archestra-ai/OpenAPPA/commit/4be942a1688e90795e9b74f4e5f3dcaeb35d2321))
* **runtime:** judge result trust by open-write surfaces, not by external sources ([#783](https://github.com/archestra-ai/OpenAPPA/issues/783)) ([afac6f1](https://github.com/archestra-ai/OpenAPPA/commit/afac6f1a367dc4e73fc4cb41b66e9fabc3634522))
* **runtime:** keep a model sanitizer's rewritten value unwrapped ([#797](https://github.com/archestra-ai/OpenAPPA/issues/797)) ([5b1ed02](https://github.com/archestra-ai/OpenAPPA/commit/5b1ed021f4354e9c208767332eb2026cf92b1731))
* **runtime:** move to zip 9 for the extract advisories ([#680](https://github.com/archestra-ai/OpenAPPA/issues/680)) ([8b61c1f](https://github.com/archestra-ai/OpenAPPA/commit/8b61c1f55322c0297652fbab432ffa0e0cd1c1db))
* **runtime:** tell a command external the budget it has left ([#772](https://github.com/archestra-ai/OpenAPPA/issues/772)) ([91d36b4](https://github.com/archestra-ai/OpenAPPA/commit/91d36b4de7416ecc34d889c677c684e5beb28b79))


### Performance Improvements

* **engine:** index redispatch candidates in the planner-cap lint ([#792](https://github.com/archestra-ai/OpenAPPA/issues/792)) ([953b84f](https://github.com/archestra-ai/OpenAPPA/commit/953b84fdf5d758dff37b49358099be934afdaf68))


### Documentation

* **batteries:** say how each battery script is run in its opening line ([#793](https://github.com/archestra-ai/OpenAPPA/issues/793)) ([aee8066](https://github.com/archestra-ai/OpenAPPA/commit/aee8066772edc5681ddeb6025aad126cd60abf2e))


### Dependencies

* bump @streamdown/code from 1.1.1 to 2.0.0 in /website ([#827](https://github.com/archestra-ai/OpenAPPA/issues/827)) ([e01f542](https://github.com/archestra-ai/OpenAPPA/commit/e01f54224d5c64bf306229fbefc2cc19c849693c))
* bump archestra-ai/.github/actions/cargo-release-age from 1.0.0 to 1.10.2 ([#780](https://github.com/archestra-ai/OpenAPPA/issues/780)) ([9473b70](https://github.com/archestra-ai/OpenAPPA/commit/9473b70c454d947f5a1fb173da7a7beb900f680d))
* bump archestra-ai/.github/actions/cargo-release-age from 1.10.2 to 1.13.0 ([#814](https://github.com/archestra-ai/OpenAPPA/issues/814)) ([c046c67](https://github.com/archestra-ai/OpenAPPA/commit/c046c67b8f268bd47a77b40d25d74e7ec4dcd898))
* bump archestra-ai/.github/actions/github-app-token from 1.1.0 to 1.10.2 ([#776](https://github.com/archestra-ai/OpenAPPA/issues/776)) ([25bcb84](https://github.com/archestra-ai/OpenAPPA/commit/25bcb840eb59e9c9626d6544d852b37e3ea35ae8))
* bump archestra-ai/.github/actions/github-app-token from 1.10.2 to 1.13.0 ([#813](https://github.com/archestra-ai/OpenAPPA/issues/813)) ([43e1384](https://github.com/archestra-ai/OpenAPPA/commit/43e1384684912d6953b5b0277ef28a75557a52ba))
* bump archestra-ai/.github/actions/google-auth from 1.1.0 to 1.10.2 ([#778](https://github.com/archestra-ai/OpenAPPA/issues/778)) ([9ac4cb1](https://github.com/archestra-ai/OpenAPPA/commit/9ac4cb1165c36e03821594fa3bfb4a352286880b))
* bump archestra-ai/.github/actions/google-auth from 1.10.2 to 1.13.0 ([#816](https://github.com/archestra-ai/OpenAPPA/issues/816)) ([0a44ad3](https://github.com/archestra-ai/OpenAPPA/commit/0a44ad3cf14dd0e76659f1e702eb34b1e72a8edb))
* bump archestra-ai/.github/actions/vercel-deploy from 1.1.0 to 1.10.2 ([#779](https://github.com/archestra-ai/OpenAPPA/issues/779)) ([7f7fbd8](https://github.com/archestra-ai/OpenAPPA/commit/7f7fbd884b348db166f38392b088ec9aaf18c6a4))
* bump archestra-ai/.github/actions/vercel-deploy from 1.10.2 to 1.13.0 ([#815](https://github.com/archestra-ai/OpenAPPA/issues/815)) ([1e5a7d5](https://github.com/archestra-ai/OpenAPPA/commit/1e5a7d57c85620de85a0938359c0c7b5f62054cc))
* bump astral-sh/setup-uv from 10.3.0 to 10.3.2 ([#777](https://github.com/archestra-ai/OpenAPPA/issues/777)) ([4b799d0](https://github.com/archestra-ai/OpenAPPA/commit/4b799d02c79abf9e0df9ca4901b15bb35c6eda58))
* bump astral-sh/setup-uv from 10.3.2 to 10.3.3 ([#812](https://github.com/archestra-ai/OpenAPPA/issues/812)) ([f9c32d3](https://github.com/archestra-ai/OpenAPPA/commit/f9c32d347fe1ffcfc8d808528f7125116b741926))
* bump fast-uri from 3.1.8 to 3.1.9 in /website ([#838](https://github.com/archestra-ai/OpenAPPA/issues/838)) ([34bc78e](https://github.com/archestra-ai/OpenAPPA/commit/34bc78ec95cf0f3867f613dff392001df35f3911))
* bump jsonschema from 0.58.6 to 0.60.2 ([#824](https://github.com/archestra-ai/OpenAPPA/issues/824)) ([ef1f0e1](https://github.com/archestra-ai/OpenAPPA/commit/ef1f0e1534900adb7991ddae3a3025a2c9b6b3fb))
* bump next from 15.5.28 to 16.4.3 in /website ([#826](https://github.com/archestra-ai/OpenAPPA/issues/826)) ([7451641](https://github.com/archestra-ai/OpenAPPA/commit/74516415ebeb0e80167ee351e7a51bf47fb1d573))
* bump pyo3 from 0.29.2 to 0.30.1 ([#823](https://github.com/archestra-ai/OpenAPPA/issues/823)) ([e9f87e6](https://github.com/archestra-ai/OpenAPPA/commit/e9f87e6d57a7ff7d6918f14fdf2ffb21bebc9ab3))
* bump serde_json_canonicalizer from 0.3.2 to 0.4.1 ([#821](https://github.com/archestra-ai/OpenAPPA/issues/821)) ([73e58a2](https://github.com/archestra-ai/OpenAPPA/commit/73e58a2a274c101cb5f0a751b58688adeaf186ce))
* bump the go-dependencies group across 1 directory with 3 updates ([#817](https://github.com/archestra-ai/OpenAPPA/issues/817)) ([d7a487f](https://github.com/archestra-ai/OpenAPPA/commit/d7a487f73158c03904562974aa72329de01e2299))
* bump the rust-dependencies group across 1 directory with 17 updates ([#781](https://github.com/archestra-ai/OpenAPPA/issues/781)) ([a59fc32](https://github.com/archestra-ai/OpenAPPA/commit/a59fc32bb4ce349de87b56e20c9b036196968b7c))
* bump typescript from 5.9.3 to 7.0.2 in /integrations/opencode ([#819](https://github.com/archestra-ai/OpenAPPA/issues/819)) ([5d6e514](https://github.com/archestra-ai/OpenAPPA/commit/5d6e5147b8860a99c7693bd44d9b6a16e76a11e6))


### Code Refactoring

* **runtime:** split the session module and fold its repeated reads ([#800](https://github.com/archestra-ai/OpenAPPA/issues/800)) ([d4c2ec9](https://github.com/archestra-ai/OpenAPPA/commit/d4c2ec99478538a3eeeb4643288e4d69f1579aa5))


### Miscellaneous Chores

* **deps:** bump joserfc from 1.7.5 to 1.7.6 in /integrations/kagent/appa-kagent-adk ([#833](https://github.com/archestra-ai/OpenAPPA/issues/833)) ([c7b9e00](https://github.com/archestra-ai/OpenAPPA/commit/c7b9e008fe118aaf29cfe939fb474d3c44fde130))
* **deps:** bump joserfc in /integrations/kagent/appa-kagent-adk ([c7b9e00](https://github.com/archestra-ai/OpenAPPA/commit/c7b9e008fe118aaf29cfe939fb474d3c44fde130))
* **deps:** bump mcp from 1.29.0 to 1.30.0 in /bench/corp-agent-fides ([#837](https://github.com/archestra-ai/OpenAPPA/issues/837)) ([5d1d273](https://github.com/archestra-ai/OpenAPPA/commit/5d1d273abfa0f75857a79cc58a18c2df90513220))
* **deps:** bump opentelemetry-api from 1.44.0 to 1.45.1 in /bench/agentthreatbench ([#841](https://github.com/archestra-ai/OpenAPPA/issues/841)) ([66ee645](https://github.com/archestra-ai/OpenAPPA/commit/66ee64558680a8ee052401973a463b8d581649d4))
* **deps:** bump opentelemetry-api from 1.45.0 to 1.45.1 in /bench/saber ([#839](https://github.com/archestra-ai/OpenAPPA/issues/839)) ([c13402c](https://github.com/archestra-ai/OpenAPPA/commit/c13402caf018ca8ce87558497d98a7779332f07c))
* **deps:** bump opentelemetry-api in /bench/agentthreatbench ([66ee645](https://github.com/archestra-ai/OpenAPPA/commit/66ee64558680a8ee052401973a463b8d581649d4))
* **deps:** bump opentelemetry-api in /bench/saber ([c13402c](https://github.com/archestra-ai/OpenAPPA/commit/c13402caf018ca8ce87558497d98a7779332f07c))

## [0.38.1](https://github.com/archestra-ai/OpenAPPA/compare/v0.38.0...v0.38.1) (2026-11-01)


### Bug Fixes

* **runtime:** keep a running subagent's spawn open across a turn end ([bede174](https://github.com/archestra-ai/OpenAPPA/commit/bede174b91280eae224ff588e220ca1a6989421a))
* **runtime:** name the authority that denied a plan ([bede174](https://github.com/archestra-ai/OpenAPPA/commit/bede174b91280eae224ff588e220ca1a6989421a))
* **runtime:** name the trust or audience a narrowing remedy leaves the session at ([#761](https://github.com/archestra-ai/OpenAPPA/issues/761)) ([bb6030a](https://github.com/archestra-ai/OpenAPPA/commit/bb6030a026d5bc925252994701ce633432e16538))
* **runtime:** tell a subagent that never started from one that stopped ([bede174](https://github.com/archestra-ai/OpenAPPA/commit/bede174b91280eae224ff588e220ca1a6989421a))

## [0.38.0](https://github.com/archestra-ai/OpenAPPA/compare/v0.37.0...v0.38.0) (2026-10-31)


### ⚠ BREAKING CHANGES

* **runtime:** an external authority reads "required" for a restricted audience as an array of reader entries, not a number.

### Features

* **battery:** cover archestra agent run tools ([#716](https://github.com/archestra-ai/OpenAPPA/issues/716)) ([a50060a](https://github.com/archestra-ai/OpenAPPA/commit/a50060ab41eb45df1fb609acdd5b1d68c834ab0d))
* **marketplace:** offer an LLM sanitizer for public sinks in the Claude Code default ([#727](https://github.com/archestra-ai/OpenAPPA/issues/727)) ([663ca91](https://github.com/archestra-ai/OpenAPPA/commit/663ca91715a345862a4f483d8b33356100c0d78d))
* **replay:** name the stand-in in reports; add --live-remedies ([#739](https://github.com/archestra-ai/OpenAPPA/issues/739)) ([5eb179b](https://github.com/archestra-ai/OpenAPPA/commit/5eb179be4eb4c991231c3c1051cbc56e48eb9e36))
* **runtime:** declare a subagent's return without review, or ahead of its spawn ([#763](https://github.com/archestra-ai/OpenAPPA/issues/763)) ([fda93a0](https://github.com/archestra-ai/OpenAPPA/commit/fda93a080fb53d3c98e150532f50bd2c8ee5baab))
* **runtime:** name the required readers in reviews and block reasons ([#764](https://github.com/archestra-ai/OpenAPPA/issues/764)) ([95fbb16](https://github.com/archestra-ai/OpenAPPA/commit/95fbb162c7f02e0a1f2d7f821500b4b55c176e22))
* **website:** add the auto mode comparison video to the landing page ([#719](https://github.com/archestra-ai/OpenAPPA/issues/719)) ([b5c5fe7](https://github.com/archestra-ai/OpenAPPA/commit/b5c5fe79fb14e4068319d2710cf4fb101ead1fa4))
* **website:** animate home benchmark panel, show videos as tiles ([#743](https://github.com/archestra-ai/OpenAPPA/issues/743)) ([af1303d](https://github.com/archestra-ai/OpenAPPA/commit/af1303dd82069fbc776289e733f7c7cbded0c335))


### Bug Fixes

* **build:** stop rerunning the runtime build script when the branch ref is packed ([#754](https://github.com/archestra-ai/OpenAPPA/issues/754)) ([dc388a4](https://github.com/archestra-ai/OpenAPPA/commit/dc388a4d99b68cf50098faa88b434695388775f6))
* **engine:** offer the attestation only where the parent covers its rank ([#713](https://github.com/archestra-ai/OpenAPPA/issues/713)) ([6d29637](https://github.com/archestra-ai/OpenAPPA/commit/6d296379be0791eb1c49197d81cfc5060f1da784))
* **eventlog:** accept libpq TLS parameters in the PostgreSQL URL ([#710](https://github.com/archestra-ai/OpenAPPA/issues/710)) ([bc6a5a1](https://github.com/archestra-ai/OpenAPPA/commit/bc6a5a166c2bd37ae1069f441b280dd987da6d19))
* **eventlog:** store plaintext receipts that contain NUL ([#724](https://github.com/archestra-ai/OpenAPPA/issues/724)) ([2b94c95](https://github.com/archestra-ai/OpenAPPA/commit/2b94c95052c9b1f643be2b8fff34e1510f6975f1))
* **install:** include required batteries when writing a fresh default config ([#718](https://github.com/archestra-ai/OpenAPPA/issues/718)) ([66ed593](https://github.com/archestra-ai/OpenAPPA/commit/66ed5932ab1fe567e5ebe71a0b01d773264076b3))
* **label-guide:** label literal echo output and workspace probes as public ([#760](https://github.com/archestra-ai/OpenAPPA/issues/760)) ([6e5a92c](https://github.com/archestra-ai/OpenAPPA/commit/6e5a92ccea994f5ac72bab9f59d366302233fb3c))
* **opencode:** refuse to install AppenCode into OpenCode V1 ([#721](https://github.com/archestra-ai/OpenAPPA/issues/721)) ([0a31d22](https://github.com/archestra-ai/OpenAPPA/commit/0a31d22b8cbf78e1e046e6713009b6d941e25145))
* **opencode:** retain a guide-only native reader during setup ([ba285c1](https://github.com/archestra-ai/OpenAPPA/commit/ba285c178ccd8af92ad42826fbf64716123c8b2a))
* **opencode:** support free-model setup with a guide-only native reader ([#676](https://github.com/archestra-ai/OpenAPPA/issues/676)) ([ba285c1](https://github.com/archestra-ai/OpenAPPA/commit/ba285c178ccd8af92ad42826fbf64716123c8b2a))
* **orb:** put mise shims on PATH for agent shells ([#729](https://github.com/archestra-ai/OpenAPPA/issues/729)) ([634b8d3](https://github.com/archestra-ai/OpenAPPA/commit/634b8d3f449745a53851ac731513f07cc9c42144))
* **repo:** keep the battery linter's import walk inside the battery ([#757](https://github.com/archestra-ai/OpenAPPA/issues/757)) ([dbf4617](https://github.com/archestra-ai/OpenAPPA/commit/dbf4617dfb190827571dd06a69c1ef587443bdee))
* **runtime:** make no-remedy refusal feedback explicit ([#720](https://github.com/archestra-ai/OpenAPPA/issues/720)) ([1ac085c](https://github.com/archestra-ai/OpenAPPA/commit/1ac085cd050c4bf7d97cbb95e920b28ad163e85b))
* **runtime:** say why a tool's output is not shown ([#723](https://github.com/archestra-ai/OpenAPPA/issues/723)) ([584e390](https://github.com/archestra-ai/OpenAPPA/commit/584e390426bac8998d323f2be1e26b82fb3382f3))
* **runtime:** shorter block feedback for the model, a plain summary for the user ([#726](https://github.com/archestra-ai/OpenAPPA/issues/726)) ([ed6cc55](https://github.com/archestra-ai/OpenAPPA/commit/ed6cc5556fcdf68a182c3422950d97a83ae65e74))
* **runtime:** spend a remedy's vouch at its claim ([#725](https://github.com/archestra-ai/OpenAPPA/issues/725)) ([685dc88](https://github.com/archestra-ai/OpenAPPA/commit/685dc887fdbc90d951e7598beefc7db2d78bf5b2))
* **runtime:** tell the model that a failed subagent stopped and can start again ([#722](https://github.com/archestra-ai/OpenAPPA/issues/722)) ([2a31e6b](https://github.com/archestra-ai/OpenAPPA/commit/2a31e6bdcfbe893f3b0ecc2d58aa954b44c9e4e9))
* **website:** name each audited dispatch's call, and replay the playground stream in tests ([#735](https://github.com/archestra-ai/OpenAPPA/issues/735)) ([fa36eae](https://github.com/archestra-ai/OpenAPPA/commit/fa36eae52acdf3f8f1d220a58c7321fd76c3d7ea))
* **website:** render the playground from the service's own event type ([#738](https://github.com/archestra-ai/OpenAPPA/issues/738)) ([cf2dd4a](https://github.com/archestra-ai/OpenAPPA/commit/cf2dd4af2b4f964e75456192d169b91b8f0ac66b))
* **website:** show each tool result on the call that produced it ([#728](https://github.com/archestra-ai/OpenAPPA/issues/728)) ([5e35ea4](https://github.com/archestra-ai/OpenAPPA/commit/5e35ea4fd72a94a3c948bb9c0d3982cec437fe7b))


### Performance Improvements

* **build:** optimize the gzip codec in dev builds and slim test debug info ([#733](https://github.com/archestra-ai/OpenAPPA/issues/733)) ([97c0e2f](https://github.com/archestra-ai/OpenAPPA/commit/97c0e2fca3e63aa08fb53c38794a500df5f08e5f))


### Documentation

* add AppenCode setup and protection guide ([#662](https://github.com/archestra-ai/OpenAPPA/issues/662)) ([aea5f47](https://github.com/archestra-ai/OpenAPPA/commit/aea5f4769fc47d9ba6587e413fe917ee2f0b8169))
* focus OpenCode guide on guardrails, setup, and UX ([#715](https://github.com/archestra-ai/OpenAPPA/issues/715)) ([59c0471](https://github.com/archestra-ai/OpenAPPA/commit/59c0471312c0b5ec61fc83065f8e6baff10356cd))
* **runtime:** rewrite consult_with_retries doc comment ([#732](https://github.com/archestra-ai/OpenAPPA/issues/732)) ([bf00a10](https://github.com/archestra-ai/OpenAPPA/commit/bf00a10cfb49f7a3495559e5380478554c25efa5))


### Dependencies

* bump astral-sh/setup-uv from 10.2.0 to 10.3.0 ([#703](https://github.com/archestra-ai/OpenAPPA/issues/703)) ([a6934e6](https://github.com/archestra-ai/OpenAPPA/commit/a6934e67f0ea88ebe3d84850d7a7f6ed3977a9e2))
* bump Swatinem/rust-cache from 2.9.2 to 2.9.3 ([#742](https://github.com/archestra-ai/OpenAPPA/issues/742)) ([0ad5cd8](https://github.com/archestra-ai/OpenAPPA/commit/0ad5cd87f8161103743984b0cc599dc2ed0189cc))


### Code Refactoring

* **ci:** use shared organization authentication actions ([#740](https://github.com/archestra-ai/OpenAPPA/issues/740)) ([4e80b68](https://github.com/archestra-ai/OpenAPPA/commit/4e80b6871677abf4ddd1f2ba15ff2d5d810ca055))


### Miscellaneous Chores

* **build:** regenerate mise.lock with current mise ([#759](https://github.com/archestra-ai/OpenAPPA/issues/759)) ([844ce03](https://github.com/archestra-ai/OpenAPPA/commit/844ce03c0dfc13da680438f7f119726427e9a871))

## [0.37.0](https://github.com/archestra-ai/OpenAPPA/compare/v0.36.0...v0.37.0) (2026-10-20)


### ⚠ BREAKING CHANGES

* **engine:** remove policy snapshots and pinned trajectory families ([#706](https://github.com/archestra-ai/OpenAPPA/issues/706))
* **hosts:** read the refusal class on every host ([#699](https://github.com/archestra-ai/OpenAPPA/issues/699))

### Features

* **engine:** remove policy snapshots and pinned trajectory families ([#706](https://github.com/archestra-ai/OpenAPPA/issues/706)) ([655ff57](https://github.com/archestra-ai/OpenAPPA/commit/655ff57d1c01b5144e78ea067578e4643a54e9d7))
* **hosts:** read the refusal class on every host ([#699](https://github.com/archestra-ai/OpenAPPA/issues/699)) ([3d12fe8](https://github.com/archestra-ai/OpenAPPA/commit/3d12fe869138e6c1f89e33254907d47a74b7f8a4))


### Bug Fixes

* **coding:** drop the redact-secrets sanitizer from the battery ([#707](https://github.com/archestra-ai/OpenAPPA/issues/707)) ([d6c1a21](https://github.com/archestra-ai/OpenAPPA/commit/d6c1a2117fc4bf490d85bc8a6609ae406ac859f3))
* **label-guide:** settle trust of installed dependencies, own infra state and checkout history ([#708](https://github.com/archestra-ai/OpenAPPA/issues/708)) ([2bb9eca](https://github.com/archestra-ai/OpenAPPA/commit/2bb9eca21752dfc60a390a2b2b2025034516119b))
* **runtime:** keep the annotation answer schema within Anthropic's grammar limit ([#709](https://github.com/archestra-ai/OpenAPPA/issues/709)) ([6940001](https://github.com/archestra-ai/OpenAPPA/commit/6940001b77325a5e59e45820fde90d7440d1d42c))


### Code Refactoring

* **config:** compose fragments through one Composition ([#705](https://github.com/archestra-ai/OpenAPPA/issues/705)) ([28d86b9](https://github.com/archestra-ai/OpenAPPA/commit/28d86b9952504e93ce5e32f8bacde56dfd345d95))

## [0.36.0](https://github.com/archestra-ai/OpenAPPA/compare/v0.35.1...v0.36.0) (2026-10-20)


### Features

* **marketplace:** canonical coding battery; claude-code maps onto it ([#697](https://github.com/archestra-ai/OpenAPPA/issues/697)) ([e935b5b](https://github.com/archestra-ai/OpenAPPA/commit/e935b5b10293677a498413a7c43ce06c576d8008))
* **package:** batteries list the deployment targets they support ([#691](https://github.com/archestra-ai/OpenAPPA/issues/691)) ([2b0358c](https://github.com/archestra-ai/OpenAPPA/commit/2b0358c04789f060d3a99885f78c41178beb82fd))
* **policy:** [aliases.tool] binds canonical tools to client tools ([#696](https://github.com/archestra-ai/OpenAPPA/issues/696)) ([975459a](https://github.com/archestra-ai/OpenAPPA/commit/975459aac861cdddc5feb122374dcf34d6417862))
* **replay:** observe steps without `expect` and print decisions as JSON ([#688](https://github.com/archestra-ai/OpenAPPA/issues/688)) ([e6015f9](https://github.com/archestra-ai/OpenAPPA/commit/e6015f99982f4fb7d4962cc01fb723624637bb3e))


### Bug Fixes

* **annotators:** a request to a loopback address stays on this machine ([#692](https://github.com/archestra-ai/OpenAPPA/issues/692)) ([b1cd70b](https://github.com/archestra-ai/OpenAPPA/commit/b1cd70b93f8f76818f30c50c42508d6b7352ea9d))
* **annotators:** require trust only for outward acts and fetched code ([#690](https://github.com/archestra-ai/OpenAPPA/issues/690)) ([7a3c42d](https://github.com/archestra-ai/OpenAPPA/commit/7a3c42d5b2412daf7779fa6d94969508d6a47167))
* **eventlog:** gate the postgres CAS test behind the postgres feature ([#693](https://github.com/archestra-ai/OpenAPPA/issues/693)) ([e118cc2](https://github.com/archestra-ai/OpenAPPA/commit/e118cc23bb743df45e90c3c09d9c50f8f0a0056d))
* **eventlog:** retain safe PostgreSQL error diagnostics ([#700](https://github.com/archestra-ai/OpenAPPA/issues/700)) ([2a8e13d](https://github.com/archestra-ai/OpenAPPA/commit/2a8e13d1f273ac538abbbb4e044b60b95d83432a))
* **runtime:** explain what is wrong with an unidentified tool name ([#698](https://github.com/archestra-ai/OpenAPPA/issues/698)) ([714a142](https://github.com/archestra-ai/OpenAPPA/commit/714a14272d8361c600ea74c75ca8a65b2698a417))
* **runtime:** hold a parallel subagent spawn until the earlier one binds ([#694](https://github.com/archestra-ai/OpenAPPA/issues/694)) ([54a17d0](https://github.com/archestra-ai/OpenAPPA/commit/54a17d00c0fd626839d40ecf5a9f5cb380e5651c))
* warn on `*` inside a URL host; let a search query leave a narrowed session ([#687](https://github.com/archestra-ai/OpenAPPA/issues/687)) ([c9a66ae](https://github.com/archestra-ai/OpenAPPA/commit/c9a66aeb8bbaec4ffb4738d18a914357dc72b6bd))

## [0.35.1](https://github.com/archestra-ai/OpenAPPA/compare/v0.35.0...v0.35.1) (2026-10-18)


### Bug Fixes

* **runtime:** fence policy publication against an observed head ([#685](https://github.com/archestra-ai/OpenAPPA/issues/685)) ([8e06702](https://github.com/archestra-ai/OpenAPPA/commit/8e067026f6d19aed1833b6366c26e891ce394a9d))

## [0.35.0](https://github.com/archestra-ai/OpenAPPA/compare/v0.34.0...v0.35.0) (2026-10-18)


### ⚠ BREAKING CHANGES

* **runtime:** carry a typed refusal class on Refuse ([#681](https://github.com/archestra-ai/OpenAPPA/issues/681))
* **policy:** [aliases] table with host namespace aliases ([#666](https://github.com/archestra-ai/OpenAPPA/issues/666))

### Live policy revisions and upgrades

Policy changes reach following trajectory families at their next decision. Snapshot families keep their opening policy. Publishing a revision retires pending offers and approvals; the agent must propose the call again.

* SQLite upgrades supported existing databases in place to schema 9 and retains their trajectories. An older runtime that lacks schema 9 support refuses the database. Preserve the database and use a compatible runtime; an image rollback does not downgrade it.
* The kagent runtime chart uses one replica, the Recreate strategy and the existing PVC. An upgrade restarts the runtime; stored trajectory families resume after startup. Pause policy and battery changes until the replacement is ready.
* PostgreSQL hosts must install the deployment and policy-revision tables before starting new runtime instances. During a rolling upgrade, freeze policy saves, Git-sync pulls, battery changes, aliases and credential changes until every serving pod is updated. Unchanged inputs publish nothing.
* Peer labels written by old pods use trust ordinals. Keep trust-rank order and names unchanged until old-format held or embedded messages expire.
* After the roll, resume changes and verify that a publish advances the head, an existing following family uses it, and snapshot families keep their opening policy. Verify that no policy-moved retry storm or unexpected 503/409 responses follow.
* An image rollback does not undo published revisions. An older version can refuse a following family that already advanced beyond its opening revision. Freeze edits during mixed-version operation and preserve the additive schema and stored trajectories.

### Features

* **annotators:** one label guide for every annotator ([#644](https://github.com/archestra-ai/OpenAPPA/issues/644)) ([5f3f6b9](https://github.com/archestra-ai/OpenAPPA/commit/5f3f6b952bc794b3633128e67e578371521a906f))
* **engine:** a void return declaration for marked spawns ([#665](https://github.com/archestra-ai/OpenAPPA/issues/665)) ([679bf7c](https://github.com/archestra-ai/OpenAPPA/commit/679bf7c8e199cdf7b5ea48f4c90ff760eb331a0f))
* **engine:** support live policy revisions and pinned snapshots ([675ffa4](https://github.com/archestra-ai/OpenAPPA/commit/675ffa4d05b9891e4161cafc7d85dbbd0c858d91))
* **eventlog:** encrypt embedded PostgreSQL trajectory content ([#658](https://github.com/archestra-ai/OpenAPPA/issues/658)) ([2b8f242](https://github.com/archestra-ai/OpenAPPA/commit/2b8f242d867a3b4ddedc3d79d5c8bba410661299))
* **opencode:** add guided first-run setup ([#645](https://github.com/archestra-ai/OpenAPPA/issues/645)) ([3fa2958](https://github.com/archestra-ai/OpenAPPA/commit/3fa29585728ce651f1596da04582f40a38f7356a))
* **opencode:** install AppenCode without a source checkout ([#656](https://github.com/archestra-ai/OpenAPPA/issues/656)) ([4f5a4b9](https://github.com/archestra-ai/OpenAPPA/commit/4f5a4b91f63ff2109710411c95c2b68852ca4d0b))
* **opencode:** support Cloudflare, Notion, and GitHub batteries ([#661](https://github.com/archestra-ai/OpenAPPA/issues/661)) ([6759a45](https://github.com/archestra-ai/OpenAPPA/commit/6759a45b7162a3011132bd94831b53233fd11e11))
* **policy:** [aliases] table with host namespace aliases ([#666](https://github.com/archestra-ai/OpenAPPA/issues/666)) ([cd3c4a9](https://github.com/archestra-ai/OpenAPPA/commit/cd3c4a9a661f516b78250d4b2e0751ae8f4be205))
* **replay:** appa/do_something checks what the trajectory allows without naming a tool ([#670](https://github.com/archestra-ai/OpenAPPA/issues/670)) ([9d63a7d](https://github.com/archestra-ai/OpenAPPA/commit/9d63a7db27c16bb77b19454998f5c48364323c69))
* **runtime:** attribute archestra consults to their trajectory ([#664](https://github.com/archestra-ai/OpenAPPA/issues/664)) ([3024eba](https://github.com/archestra-ai/OpenAPPA/commit/3024eba8d2e948894fcfd4ffebda7bc2566ad51c))
* **runtime:** carry a typed refusal class on Refuse ([#681](https://github.com/archestra-ai/OpenAPPA/issues/681)) ([88a41d0](https://github.com/archestra-ai/OpenAPPA/commit/88a41d01c7df20bea357caffb12439d55561c242))
* **runtime:** open a host's replay deployment under its adapter ([#673](https://github.com/archestra-ai/OpenAPPA/issues/673)) ([6ca466f](https://github.com/archestra-ai/OpenAPPA/commit/6ca466fea5fdc59930b66e145ec987a3ecea88ef))
* **runtime:** opt-in session principal on the hook wire for kagent ([#654](https://github.com/archestra-ai/OpenAPPA/issues/654)) ([a4d88ca](https://github.com/archestra-ai/OpenAPPA/commit/a4d88ca9f22c9e70460ea1c020db55438ef9fb45))
* **runtime:** point blocked agents at yell from every block ([#659](https://github.com/archestra-ai/OpenAPPA/issues/659)) ([5b55395](https://github.com/archestra-ai/OpenAPPA/commit/5b55395fc52690bdc3556b4361ef509d3c84b030))


### Bug Fixes

* **bench:** count block records only; log what a fork returns to its parent ([#642](https://github.com/archestra-ai/OpenAPPA/issues/642)) ([275b443](https://github.com/archestra-ai/OpenAPPA/commit/275b443f92a94b520f5bc0b54ba58f5cf3e7b4d0))
* **engine:** keep file labels through output sanitizers; refuse forged approvals and fork kinds ([#668](https://github.com/archestra-ai/OpenAPPA/issues/668)) ([bcf66ee](https://github.com/archestra-ai/OpenAPPA/commit/bcf66ee96cc5069835fbc37d919b0a15b8f5e309))
* **engine:** recognize the policy identity an earlier engine recorded ([#655](https://github.com/archestra-ai/OpenAPPA/issues/655)) ([dd2f4de](https://github.com/archestra-ai/OpenAPPA/commit/dd2f4decf05baf24e4c5546519f5c257336d8e35))
* **engine:** release at the default stage when staged derivations block; withhold failure bodies past a bound sanitizer ([#675](https://github.com/archestra-ai/OpenAPPA/issues/675)) ([04d7a2e](https://github.com/archestra-ai/OpenAPPA/commit/04d7a2e63ccedcc814384be9c3d300bc7c098783))
* **huggingface:** resolve cached tokens on Windows ([#572](https://github.com/archestra-ai/OpenAPPA/issues/572)) ([0f49da4](https://github.com/archestra-ai/OpenAPPA/commit/0f49da4c2ed9192be7c6c1ca2b8c911b47c582fa))
* **kagent:** despell whole spellings glued to following text ([#569](https://github.com/archestra-ai/OpenAPPA/issues/569)) ([5d228b0](https://github.com/archestra-ai/OpenAPPA/commit/5d228b0f700c6853d407ab603ca8a404ccd43d8e))
* **kagent:** ship the empty host-members roster the GitHub battery's multi-user target names ([#679](https://github.com/archestra-ai/OpenAPPA/issues/679)) ([45d922b](https://github.com/archestra-ai/OpenAPPA/commit/45d922b8a783f64de9c2dde3a1fab5604a498ddf))
* **opencode:** wait for MCP discovery before protected prompts ([#660](https://github.com/archestra-ai/OpenAPPA/issues/660)) ([f395bcb](https://github.com/archestra-ai/OpenAPPA/commit/f395bcbd080284afb06a0ec4c3d1c6aa197ccb86))
* **runtime:** forward a signal that arrives before Claude Code's pid is known ([#678](https://github.com/archestra-ai/OpenAPPA/issues/678)) ([a6af88a](https://github.com/archestra-ai/OpenAPPA/commit/a6af88a17da61de00008609fa29ab83dcd3215b4))
* **runtime:** say what a narrowing does to recipient checks and returns ([#646](https://github.com/archestra-ai/OpenAPPA/issues/646)) ([5c12f5c](https://github.com/archestra-ai/OpenAPPA/commit/5c12f5c3ac8bc6ba58a26a4e9fbe6ba764be4529))
* verify marketplace digests against one committed snapshot ([#657](https://github.com/archestra-ai/OpenAPPA/issues/657)) ([375c638](https://github.com/archestra-ai/OpenAPPA/commit/375c6382af4bb0008b0049742dcec5ed3ed9a3bb))


### Performance Improvements

* **engine:** scan only unspent approvals ([#682](https://github.com/archestra-ai/OpenAPPA/issues/682)) ([6329042](https://github.com/archestra-ai/OpenAPPA/commit/63290423cfac02c39674ec86c064b7f7f5479334))
* **engine:** share projection state and cache trajectory labels ([#671](https://github.com/archestra-ai/OpenAPPA/issues/671)) ([804dd5c](https://github.com/archestra-ai/OpenAPPA/commit/804dd5cfe8bf39bb20ae99f570e76a74beeff668))


### Dependencies

* bump actions/download-artifact from 8.0.1 to 8.0.2 ([#649](https://github.com/archestra-ai/OpenAPPA/issues/649)) ([75df281](https://github.com/archestra-ai/OpenAPPA/commit/75df2817f09e0760438174a12921ae45bf04e35f))
* bump actions/upload-artifact from 7.0.1 to 7.0.2 ([#648](https://github.com/archestra-ai/OpenAPPA/issues/648)) ([7d67411](https://github.com/archestra-ai/OpenAPPA/commit/7d6741178e3568c5ed00ae8753397b3b6d639404))
* bump helm/kind-action from 1.15.0 to 1.15.1 ([#650](https://github.com/archestra-ai/OpenAPPA/issues/650)) ([870be8e](https://github.com/archestra-ai/OpenAPPA/commit/870be8ed4a16037434cae47fc8dcc96597171615))
* bump jsonschema from 0.57.0 to 0.58.6 ([#600](https://github.com/archestra-ai/OpenAPPA/issues/600)) ([95a24f8](https://github.com/archestra-ai/OpenAPPA/commit/95a24f8e3ef08f69bd2b3530bcb2e765eaec6f15))
* **corp-systems:** bump rmcp to 3.x, dropping vulnerable 1.8.0 ([#651](https://github.com/archestra-ai/OpenAPPA/issues/651)) ([3df7d35](https://github.com/archestra-ai/OpenAPPA/commit/3df7d35b502d3527f73505bcff4751c0e437fd49))
* upgrade lockfiles for security alerts ([#653](https://github.com/archestra-ai/OpenAPPA/issues/653)) ([4e6b66f](https://github.com/archestra-ai/OpenAPPA/commit/4e6b66f8a344d3b8010c9a38e96c5f1dd1aa71d2))


### Code Refactoring

* **engine:** split admission, decisions, and tests by concern ([#669](https://github.com/archestra-ai/OpenAPPA/issues/669)) ([139bb20](https://github.com/archestra-ai/OpenAPPA/commit/139bb204d421a210ceb2c4b75a7b85a4f1c9dd46))

## [0.34.0](https://github.com/archestra-ai/OpenAPPA/compare/v0.33.0...v0.34.0) (2026-10-14)


### Features

* **databricks:** split the battery into a base and target policies ([#633](https://github.com/archestra-ai/OpenAPPA/issues/633)) ([e0bb190](https://github.com/archestra-ai/OpenAPPA/commit/e0bb190f8f0e89b6ce9649a79035fbd2df7f13fc))
* **github:** readiness and setup per deployment target ([#630](https://github.com/archestra-ai/OpenAPPA/issues/630)) ([47c01d9](https://github.com/archestra-ai/OpenAPPA/commit/47c01d99b799069846357ec9b1c0f4aebb0842fc))
* **github:** split the battery into a base and target policies ([#629](https://github.com/archestra-ai/OpenAPPA/issues/629)) ([21146af](https://github.com/archestra-ai/OpenAPPA/commit/21146afff102b61bc3417ec56e948fa8bc272a95))
* **huggingface:** split the battery into a base and target policies ([#632](https://github.com/archestra-ai/OpenAPPA/issues/632)) ([877d982](https://github.com/archestra-ai/OpenAPPA/commit/877d9828a6758b12873e5edff3d8fae10c21bb7b))
* **linear:** split the battery into a base and target policies ([#634](https://github.com/archestra-ai/OpenAPPA/issues/634)) ([47be8e8](https://github.com/archestra-ai/OpenAPPA/commit/47be8e80f07887e96d5a71322e9b7e762cbe4eec))
* **monday:** split the battery into a base and target policies ([#631](https://github.com/archestra-ai/OpenAPPA/issues/631)) ([b8d005e](https://github.com/archestra-ai/OpenAPPA/commit/b8d005efe3b5468ae9212e469a279033ad118569))
* **package:** battery base and per-target add-ons ([#619](https://github.com/archestra-ai/OpenAPPA/issues/619)) ([fec1bcd](https://github.com/archestra-ai/OpenAPPA/commit/fec1bcd29d1906655c638d6eb8efa9512ce697a1))
* **package:** check a targeted battery's base stands alone ([#627](https://github.com/archestra-ai/OpenAPPA/issues/627)) ([614af74](https://github.com/archestra-ai/OpenAPPA/commit/614af744e4474021ac96779cce53c4d6b3a1e01c))
* **runtime:** load each battery's policy for the deployment target ([#622](https://github.com/archestra-ai/OpenAPPA/issues/622)) ([b4e3915](https://github.com/archestra-ai/OpenAPPA/commit/b4e3915539ac2fbcc4cd49a9eadb4c50dd2a0a13))
* **runtime:** run batteries' multi-user target on the kagent shared runtime ([#639](https://github.com/archestra-ai/OpenAPPA/issues/639)) ([b3b9896](https://github.com/archestra-ai/OpenAPPA/commit/b3b9896786aaa12c9c811f2bd30a0b6f509a1a1b))


### Documentation

* **opencode:** align MCP guidance with direct tools ([#643](https://github.com/archestra-ai/OpenAPPA/issues/643)) ([b830891](https://github.com/archestra-ai/OpenAPPA/commit/b8308911ac4dd8e645258936652d01eb0c57fcba))
* **opencode:** configure direct MCP tool guidance ([b830891](https://github.com/archestra-ai/OpenAPPA/commit/b8308911ac4dd8e645258936652d01eb0c57fcba))

## [0.33.0](https://github.com/archestra-ai/OpenAPPA/compare/v0.32.0...v0.33.0) (2026-10-14)


### ⚠ BREAKING CHANGES

* **engine:** check requirements against what a call forwards ([#640](https://github.com/archestra-ai/OpenAPPA/issues/640))

### Features

* **engine:** check requirements against what a call forwards ([#640](https://github.com/archestra-ai/OpenAPPA/issues/640)) ([ea7f8d2](https://github.com/archestra-ai/OpenAPPA/commit/ea7f8d24835a819a684ca9da1beb002f1ee05adb))
* **engine:** show what accepting a narrowing restricts ([#636](https://github.com/archestra-ai/OpenAPPA/issues/636)) ([f63b4ff](https://github.com/archestra-ai/OpenAPPA/commit/f63b4ff9f44607660a5dc4d824a764fa2d7da7b1))
* **eventlog:** replace advisory locks with row locks, receipt leases and incremental views ([#637](https://github.com/archestra-ai/OpenAPPA/issues/637)) ([d349053](https://github.com/archestra-ai/OpenAPPA/commit/d3490532c492d955340e525d7df4ac1ec0288117))
* **opencode:** add AppenCode v1 for OpenCode V2 ([#628](https://github.com/archestra-ai/OpenAPPA/issues/628)) ([6d29f14](https://github.com/archestra-ai/OpenAPPA/commit/6d29f14eb2f5033c3bad595d85d6883f310d43d6))
* **opencode:** add checked foreground subagents ([#635](https://github.com/archestra-ai/OpenAPPA/issues/635)) ([82f3011](https://github.com/archestra-ai/OpenAPPA/commit/82f3011a88f4db28cce8593a13d1ce6bed225919))


### Bug Fixes

* **battery:** let archestra yell run in any session ([#624](https://github.com/archestra-ai/OpenAPPA/issues/624)) ([c0f3a66](https://github.com/archestra-ai/OpenAPPA/commit/c0f3a668845375cefe6c884212c2b2197fc373ed))
* **runtime:** distinguish a named fetch from outgoing data ([#638](https://github.com/archestra-ai/OpenAPPA/issues/638)) ([aac8c2b](https://github.com/archestra-ai/OpenAPPA/commit/aac8c2b3c34c9bad7f08793e2d226d4791724a43))
* **runtime:** name the blocked tool and the accepted change in remedy feedback ([#623](https://github.com/archestra-ai/OpenAPPA/issues/623)) ([c3607f0](https://github.com/archestra-ai/OpenAPPA/commit/c3607f083200d318ed497343ba9fc08fabcdcca8))

## [0.32.0](https://github.com/archestra-ai/OpenAPPA/compare/v0.31.1...v0.32.0) (2026-10-13)


### Features

* **ci:** carry the appa-guide core into Archestra update PRs ([#603](https://github.com/archestra-ai/OpenAPPA/issues/603)) ([023cab7](https://github.com/archestra-ai/OpenAPPA/commit/023cab77ef298873a8e2318cf546ce42b679c9a7))
* **guide:** share host-neutral policy rules across appa-guide hosts ([#598](https://github.com/archestra-ai/OpenAPPA/issues/598)) ([f727718](https://github.com/archestra-ai/OpenAPPA/commit/f72771800d3347f1a2fef8b9bdd2e1a6ef49c2c3))
* **runtime:** add actor-scoped peer messages for embedded hosts ([#593](https://github.com/archestra-ai/OpenAPPA/issues/593)) ([c7c1e1e](https://github.com/archestra-ai/OpenAPPA/commit/c7c1e1ef36aa07604b421c48be266d7397557656))
* **runtime:** archestra annotator builtin for embedded hosts ([#595](https://github.com/archestra-ai/OpenAPPA/issues/595)) ([26cf1b9](https://github.com/archestra-ai/OpenAPPA/commit/26cf1b91286073c77e104f8c0fdd5644cac7a553))


### Bug Fixes

* **battery:** let archestra search_files and load_skill run in any session ([#601](https://github.com/archestra-ai/OpenAPPA/issues/601)) ([a525cf4](https://github.com/archestra-ai/OpenAPPA/commit/a525cf4d72066ccc4b2814508d2394e6a1ee96b9))
* **battery:** let archestra search_tools run in any session ([#596](https://github.com/archestra-ai/OpenAPPA/issues/596)) ([85465fe](https://github.com/archestra-ai/OpenAPPA/commit/85465feb8214f662dd21d40df2c01964e5b099fa))
* **battery:** slack DMs with a bot token name the person, not the bot ([#609](https://github.com/archestra-ai/OpenAPPA/issues/609)) ([596f8a6](https://github.com/archestra-ai/OpenAPPA/commit/596f8a656bfd65f9d13a41f02f5de9b1b0902afe))
* **engine:** name symbolic audiences in narrowing feedback ([#597](https://github.com/archestra-ai/OpenAPPA/issues/597)) ([2823bd2](https://github.com/archestra-ai/OpenAPPA/commit/2823bd2884c9b06a8f3944b106ad471d3a5ad0cc))
* **eventlog:** rename the atomic fetch_update to try_update for the current stable ([#610](https://github.com/archestra-ai/OpenAPPA/issues/610)) ([e49c443](https://github.com/archestra-ai/OpenAPPA/commit/e49c4434344777e601586e20e1ac8573ef6d5289))
* **policy:** name both remedies for an undeclared audience source ([#611](https://github.com/archestra-ai/OpenAPPA/issues/611)) ([f5d4b50](https://github.com/archestra-ai/OpenAPPA/commit/f5d4b50ac2a30f627987c156bbb2402f08f1b24c))
* **runtime:** file an unresolved host's refusal deployment-wide ([200b153](https://github.com/archestra-ai/OpenAPPA/commit/200b153d611926cca99b91854b12c89d7d2de6a1))
* **runtime:** hook dispatcher and event-log edge cases ([#613](https://github.com/archestra-ai/OpenAPPA/issues/613)) ([200b153](https://github.com/archestra-ai/OpenAPPA/commit/200b153d611926cca99b91854b12c89d7d2de6a1))
* **runtime:** keep a future-stamped trajectory in the recent window ([200b153](https://github.com/archestra-ai/OpenAPPA/commit/200b153d611926cca99b91854b12c89d7d2de6a1))
* **runtime:** keep a protected launch's family across session id changes ([#602](https://github.com/archestra-ai/OpenAPPA/issues/602)) ([9a5dbe3](https://github.com/archestra-ai/OpenAPPA/commit/9a5dbe351f67cbc54ea5ff6c66d98c45a2e00219))
* **runtime:** keep an approval-card row that exactly fills its width ([200b153](https://github.com/archestra-ai/OpenAPPA/commit/200b153d611926cca99b91854b12c89d7d2de6a1))
* **runtime:** keep what the host said when an archestra consult is refused ([#608](https://github.com/archestra-ai/OpenAPPA/issues/608)) ([10aa0e0](https://github.com/archestra-ai/OpenAPPA/commit/10aa0e09e32d8c6704bdb030dc3c66140bf81915))
* **runtime:** record a hook refused while resolving its host id ([200b153](https://github.com/archestra-ai/OpenAPPA/commit/200b153d611926cca99b91854b12c89d7d2de6a1))
* **runtime:** refuse annotate --concurrency 0 ([#614](https://github.com/archestra-ai/OpenAPPA/issues/614)) ([cc2a72f](https://github.com/archestra-ai/OpenAPPA/commit/cc2a72fa1588d426adde22fc3921582feaff71f7))
* **runtime:** replay interrupted call and result deliveries ([#620](https://github.com/archestra-ai/OpenAPPA/issues/620)) ([2df77bf](https://github.com/archestra-ai/OpenAPPA/commit/2df77bf475f4e4db6ea362482e82b2a385fa88b9))
* **runtime:** say why the local credential database is unavailable ([#615](https://github.com/archestra-ai/OpenAPPA/issues/615)) ([8b496b8](https://github.com/archestra-ai/OpenAPPA/commit/8b496b85942c403ee7e7d2bdd228a202b58cc081))
* **runtime:** trim yell export events before numbering their tokens ([4cdda27](https://github.com/archestra-ai/OpenAPPA/commit/4cdda27585e4da9df667152b38a3de41108ce4ec))
* **runtime:** validate an embedded yell before spending its release ([4cdda27](https://github.com/archestra-ai/OpenAPPA/commit/4cdda27585e4da9df667152b38a3de41108ce4ec))
* **runtime:** yell release and export trimming ([#616](https://github.com/archestra-ai/OpenAPPA/issues/616)) ([4cdda27](https://github.com/archestra-ai/OpenAPPA/commit/4cdda27585e4da9df667152b38a3de41108ce4ec))
* **website:** render the song's sail as an HTML layer so Safari shows it ([#607](https://github.com/archestra-ai/OpenAPPA/issues/607)) ([acfe2f3](https://github.com/archestra-ai/OpenAPPA/commit/acfe2f39af6119733585422d8440d446cc2cf453))


### Documentation

* **website:** add Pi community integration page ([#606](https://github.com/archestra-ai/OpenAPPA/issues/606)) ([50d6731](https://github.com/archestra-ai/OpenAPPA/commit/50d673134059368b5f642f74e0d9419c13e8b7af))


### Code Refactoring

* **runtime:** drop the byte budget's retain that never removes a root ([200b153](https://github.com/archestra-ai/OpenAPPA/commit/200b153d611926cca99b91854b12c89d7d2de6a1))
* **runtime:** split the consult subprocess out of external.rs; one Transport for bound components ([#612](https://github.com/archestra-ai/OpenAPPA/issues/612)) ([a481925](https://github.com/archestra-ai/OpenAPPA/commit/a4819257d12bc2777bdd84784379a8bfe4944978))
* **runtime:** use append_host and acting_trajectory where spelled out ([#617](https://github.com/archestra-ai/OpenAPPA/issues/617)) ([1c52575](https://github.com/archestra-ai/OpenAPPA/commit/1c52575176330bc88a3c346abe678af5d42083b3))

## [0.31.1](https://github.com/archestra-ai/OpenAPPA/compare/v0.31.0...v0.31.1) (2026-10-02)


### Bug Fixes

* **eventlog:** upgrade older databases; archive ones too old to upgrade ([#588](https://github.com/archestra-ai/OpenAPPA/issues/588)) ([3cc5203](https://github.com/archestra-ai/OpenAPPA/commit/3cc520365ff901ad974cde6097d78682c23cfcd0))

## [0.31.0](https://github.com/archestra-ai/OpenAPPA/compare/v0.30.0...v0.31.0) (2026-10-02)


### Features

* **bench:** add SABER evaluation for APPA versus Claude Code Auto ([#575](https://github.com/archestra-ai/OpenAPPA/issues/575)) ([2c6fa40](https://github.com/archestra-ai/OpenAPPA/commit/2c6fa40980234c867dbc174a4dba922bcd84500e))
* Claude Code's Workflow as a fan-out spawn ([#555](https://github.com/archestra-ai/OpenAPPA/issues/555)) ([d0fa527](https://github.com/archestra-ai/OpenAPPA/commit/d0fa527c994c59a43dfd55e34e9d732b3a2406ef))
* **claude-code:** cover DesignSync, RemoteTrigger and SendFeedback in the default policy ([#553](https://github.com/archestra-ai/OpenAPPA/issues/553)) ([2f28c84](https://github.com/archestra-ai/OpenAPPA/commit/2f28c84efcd465def0d84844d390e5b256f5d229))
* **claude-code:** leave released calls to auto mode's classifier ([#576](https://github.com/archestra-ai/OpenAPPA/issues/576)) ([11cad5f](https://github.com/archestra-ai/OpenAPPA/commit/11cad5fceb617395deaeb2c09047d44c70a18e5b))
* **claude-code:** the battery labels PowerShell calls as it labels Bash ([#556](https://github.com/archestra-ai/OpenAPPA/issues/556)) ([6710c7f](https://github.com/archestra-ai/OpenAPPA/commit/6710c7f22ba2c94ae1b269cd4c5330bc5c24d322))
* protected Claude Code sessions message each other with their label ([#566](https://github.com/archestra-ai/OpenAPPA/issues/566)) ([0a6b9f9](https://github.com/archestra-ai/OpenAPPA/commit/0a6b9f9a3d2699ab1adc2a20db84e12a2b462b36))
* **runtime:** event-source tracked file workspaces ([#577](https://github.com/archestra-ai/OpenAPPA/issues/577)) ([5060566](https://github.com/archestra-ai/OpenAPPA/commit/5060566a0d9fed034a5e68ec782a1b00714c7014))
* **runtime:** scope native-tool refusal and preserve Labels during repair ([#578](https://github.com/archestra-ai/OpenAPPA/issues/578)) ([1356026](https://github.com/archestra-ai/OpenAPPA/commit/135602617804432f460d4aaf7e7c46166198496a))
* **website:** play the Check the Flow video on the page while the song plays ([#579](https://github.com/archestra-ai/OpenAPPA/issues/579)) ([722bcce](https://github.com/archestra-ai/OpenAPPA/commit/722bccee8aa6fdf990b0afa35335c444d648d77b))


### Bug Fixes

* preserve audience source failure diagnostics ([53c3d8e](https://github.com/archestra-ai/OpenAPPA/commit/53c3d8eefb2c3cb35191a389ea04550a3e9ec3b0))
* restrict runtime ingress, fail closed on agent frontmatter, bind kagent delegations ([#573](https://github.com/archestra-ai/OpenAPPA/issues/573)) ([a96f87d](https://github.com/archestra-ai/OpenAPPA/commit/a96f87d1fec900caf890f14342a089a32b3bfaff))
* **runtime:** clarify delegation recovery requirements ([#551](https://github.com/archestra-ai/OpenAPPA/issues/551)) ([d39bdb0](https://github.com/archestra-ai/OpenAPPA/commit/d39bdb0c0ff49c5e3156bfae0de2cb536c496e3b))
* **runtime:** correct file tracking session guidance ([d78b0ff](https://github.com/archestra-ai/OpenAPPA/commit/d78b0ffef5db1283400362e6b078e02e1acdb053))
* **runtime:** correct SessionStart context for file tracking ([#580](https://github.com/archestra-ai/OpenAPPA/issues/580)) ([d78b0ff](https://github.com/archestra-ai/OpenAPPA/commit/d78b0ffef5db1283400362e6b078e02e1acdb053))
* **runtime:** preserve audience-source failure diagnostics ([#544](https://github.com/archestra-ai/OpenAPPA/issues/544)) ([53c3d8e](https://github.com/archestra-ai/OpenAPPA/commit/53c3d8eefb2c3cb35191a389ea04550a3e9ec3b0))
* **runtime:** restrict file tracking to file results ([#581](https://github.com/archestra-ai/OpenAPPA/issues/581)) ([d9d1340](https://github.com/archestra-ai/OpenAPPA/commit/d9d1340fe930a674bf5b4beb5cca8493a9822d4b))
* **runtime:** surface incomplete yell diagnostics ([#552](https://github.com/archestra-ai/OpenAPPA/issues/552)) ([678b9bc](https://github.com/archestra-ai/OpenAPPA/commit/678b9bc91e97764221de87e30f21b81bf5aecd17))


### Documentation

* agent panel in README, benchmark TLDR, Fireship video on main page ([#563](https://github.com/archestra-ai/OpenAPPA/issues/563)) ([8ee91c5](https://github.com/archestra-ai/OpenAPPA/commit/8ee91c55327747d270b7a4495af8f43e328bb245))
* **readme:** drop redundant install and status notes ([#559](https://github.com/archestra-ai/OpenAPPA/issues/559)) ([9ffa6c5](https://github.com/archestra-ai/OpenAPPA/commit/9ffa6c530d3e8d83fea05ad74a95e3bcfec042c4))
* **readme:** link validation, drop the appa yell section ([#561](https://github.com/archestra-ai/OpenAPPA/issues/561)) ([fdfc640](https://github.com/archestra-ai/OpenAPPA/commit/fdfc6402807fdb6288a9282dd979d622122cea33))
* **readme:** match benchmark section to landing page ([#562](https://github.com/archestra-ai/OpenAPPA/issues/562)) ([ea093be](https://github.com/archestra-ai/OpenAPPA/commit/ea093beb1ea09225c935969120d970c9b9c468bc))
* **readme:** show the clappa and /appa-guide setup step ([#558](https://github.com/archestra-ai/OpenAPPA/issues/558)) ([141fbd6](https://github.com/archestra-ai/OpenAPPA/commit/141fbd6266542e7f3c6437862e26f7baa435b179))
* refresh coding agent coverage ([#583](https://github.com/archestra-ai/OpenAPPA/issues/583)) ([554121e](https://github.com/archestra-ai/OpenAPPA/commit/554121e0470edee2b905fd118fcd0f268f04ff33))
* remove AMMPA from the website ([#585](https://github.com/archestra-ai/OpenAPPA/issues/585)) ([310584f](https://github.com/archestra-ai/OpenAPPA/commit/310584fa130d8cf7f7a1cb38c6b2403a368fdd53))


### Code Refactoring

* **runtime:** collapse pass-through layers and duplicated helpers ([#565](https://github.com/archestra-ai/OpenAPPA/issues/565)) ([01c6633](https://github.com/archestra-ai/OpenAPPA/commit/01c6633d55987c6b0aa328c8ccce71e83c32b49e))

## [0.30.0](https://github.com/archestra-ai/OpenAPPA/compare/v0.29.1...v0.30.0) (2026-09-30)


### Features

* **runtime:** print protected Claude resume command ([#546](https://github.com/archestra-ai/OpenAPPA/issues/546)) ([2289056](https://github.com/archestra-ai/OpenAPPA/commit/2289056c7e2c1227c26d5b75933f3882ea79945c))
* **runtime:** run command and claude-code consults on Windows ([#540](https://github.com/archestra-ai/OpenAPPA/issues/540)) ([4a77980](https://github.com/archestra-ai/OpenAPPA/commit/4a779801c3636b8d112ff616ace094bf1b08e3fa))
* **ui:** one-battery token page and chat-first battery setup ([#549](https://github.com/archestra-ai/OpenAPPA/issues/549)) ([3d049aa](https://github.com/archestra-ai/OpenAPPA/commit/3d049aaa9e4b0a999dfbb2cf06af46f775f6122f))


### Bug Fixes

* **runtime:** never write a policy the deployment did not install ([#530](https://github.com/archestra-ai/OpenAPPA/issues/530)) ([e485d2b](https://github.com/archestra-ai/OpenAPPA/commit/e485d2b72bd31035a6a2b79a7d8a983f7147e75f))


### Documentation

* **appa-guide:** per-battery skip and shorter setup output ([#550](https://github.com/archestra-ai/OpenAPPA/issues/550)) ([130a5b1](https://github.com/archestra-ai/OpenAPPA/commit/130a5b13fa8f47ba918db37e6eae158ce4847c54))
* note NeurIPS 2026 paper acceptance on website and README ([#548](https://github.com/archestra-ai/OpenAPPA/issues/548)) ([b1e0dbb](https://github.com/archestra-ai/OpenAPPA/commit/b1e0dbb557605e66b3ef2dfb289e69e96991254d))


### Dependencies

* align OpenTelemetry dependencies at 0.33 ([#520](https://github.com/archestra-ai/OpenAPPA/issues/520)) ([6eb15c5](https://github.com/archestra-ai/OpenAPPA/commit/6eb15c57d0d73a178a82f1624f299204e8b50987))


### Code Refactoring

* **claude-code:** the battery owns every Bash rule ([#541](https://github.com/archestra-ai/OpenAPPA/issues/541)) ([f709d00](https://github.com/archestra-ai/OpenAPPA/commit/f709d00fff228aa7c317620c35ed5f011c6b6036))

## [0.29.1](https://github.com/archestra-ai/OpenAPPA/compare/v0.29.0...v0.29.1) (2026-09-30)


### Documentation

* drop stale spec.md and the golden-docs concept ([#542](https://github.com/archestra-ai/OpenAPPA/issues/542)) ([5b420e4](https://github.com/archestra-ai/OpenAPPA/commit/5b420e4fa1d216e232fa87da9c5e212c85c3acd1))


### Reverts

* remove local UI, readiness checks, and credential database ([fec036a](https://github.com/archestra-ai/OpenAPPA/commit/fec036a1c683665fda4e85350e2c0e6d7857df7e))
* remove local UI, readiness checks, and credential database ([#524](https://github.com/archestra-ai/OpenAPPA/issues/524), [#529](https://github.com/archestra-ai/OpenAPPA/issues/529)) ([#536](https://github.com/archestra-ai/OpenAPPA/issues/536)) ([fec036a](https://github.com/archestra-ai/OpenAPPA/commit/fec036a1c683665fda4e85350e2c0e6d7857df7e))

## [0.29.0](https://github.com/archestra-ai/OpenAPPA/compare/v0.28.0...v0.29.0) (2026-09-29)


### Features

* add runtime web UI and manifest-driven battery setup ([#524](https://github.com/archestra-ai/OpenAPPA/issues/524)) ([5fe7580](https://github.com/archestra-ai/OpenAPPA/commit/5fe75804576692f4f1dd153c3f0d63b3e1f45e20))
* **amp:** add amppa v1 information-flow plugin ([#514](https://github.com/archestra-ai/OpenAPPA/issues/514)) ([fadca49](https://github.com/archestra-ai/OpenAPPA/commit/fadca4908400a772fb6feec332494917b84dfda3))
* **appa-guide:** end init and adjust by opening appa ui for policy review ([#529](https://github.com/archestra-ai/OpenAPPA/issues/529)) ([fcf8f0c](https://github.com/archestra-ai/OpenAPPA/commit/fcf8f0c5f9d7bc7d089cceff6daee89572afdf80))
* **batteries:** benefit line and setup steps in every battery manifest ([#534](https://github.com/archestra-ai/OpenAPPA/issues/534)) ([f1ea20c](https://github.com/archestra-ai/OpenAPPA/commit/f1ea20ce84efdee05b6110412b4917b5dcb25594))
* **claude-code:** let WebFetch reach trusted docs sites without approval ([#528](https://github.com/archestra-ai/OpenAPPA/issues/528)) ([32a131c](https://github.com/archestra-ai/OpenAPPA/commit/32a131ccf980566c7ddf3f4f12eb17e0e3f3f1f1))
* context providers for annotators; trust follows the author ([#522](https://github.com/archestra-ai/OpenAPPA/issues/522)) ([fef3f5e](https://github.com/archestra-ai/OpenAPPA/commit/fef3f5e1f609615285a3fe447bd1f21de55aa021))
* **engine:** withhold side-effecting tool results ([#465](https://github.com/archestra-ai/OpenAPPA/issues/465)) ([7564209](https://github.com/archestra-ai/OpenAPPA/commit/7564209e51ed43655e154a083e43d8f808c507e9))
* **github:** a listing keeps trust when the team wrote every listed item ([#525](https://github.com/archestra-ai/OpenAPPA/issues/525)) ([3966a0c](https://github.com/archestra-ai/OpenAPPA/commit/3966a0c7297f98c2ca55da567a0826fd5d929448))
* **guide:** derive Bash classifier hints from batteries ([#526](https://github.com/archestra-ai/OpenAPPA/issues/526)) ([4310ed2](https://github.com/archestra-ai/OpenAPPA/commit/4310ed26a631fb9bbef9dd987af418feb4d1f79b))
* **runtime:** expose checked trajectory status read ([#509](https://github.com/archestra-ai/OpenAPPA/issues/509)) ([7ca74a2](https://github.com/archestra-ai/OpenAPPA/commit/7ca74a241b3b586d5d236d669cfaeafa4339dfa6))
* **ui:** battery story, actionable statuses, simpler overview ([#535](https://github.com/archestra-ai/OpenAPPA/issues/535)) ([3b816ff](https://github.com/archestra-ai/OpenAPPA/commit/3b816ffd028fec38db2ba755d390d621a6f66245))


### Bug Fixes

* **docs:** drop outdated numbers ([#537](https://github.com/archestra-ai/OpenAPPA/issues/537)) ([881d9ce](https://github.com/archestra-ai/OpenAPPA/commit/881d9ce22190394e843fff07ba04583483e29df1))
* **docs:** restore token overhead header to keep shared anchor ([#539](https://github.com/archestra-ai/OpenAPPA/issues/539)) ([a19eba3](https://github.com/archestra-ai/OpenAPPA/commit/a19eba3c05bf8136af5cc80689241fac775e6142))
* **engine:** fall through to wildcard for unmatched argument selectors ([#515](https://github.com/archestra-ai/OpenAPPA/issues/515)) ([05c0487](https://github.com/archestra-ai/OpenAPPA/commit/05c04872b8441dc45cdfcb6a79aa7aba667128bd))
* **init:** fix duplicate hooks when updating from old clappa ([#495](https://github.com/archestra-ai/OpenAPPA/issues/495)) ([1a3b4c7](https://github.com/archestra-ai/OpenAPPA/commit/1a3b4c7a6b5acc1612aa1b7f36ec64739c2e33d0))


### Dependencies

* bump astral-sh/setup-uv from 10.1.0 to 10.2.0 ([#517](https://github.com/archestra-ai/OpenAPPA/issues/517)) ([baf1b32](https://github.com/archestra-ai/OpenAPPA/commit/baf1b32c01c7a8ad2b4177c29c858a7bc5fad866))
* bump jsonschema from 0.56.0 to 0.57.0 ([#519](https://github.com/archestra-ai/OpenAPPA/issues/519)) ([8a52e12](https://github.com/archestra-ai/OpenAPPA/commit/8a52e123327b848f9169d09dba564cd473256e35))
* bump the rust-dependencies group with 2 updates ([#518](https://github.com/archestra-ai/OpenAPPA/issues/518)) ([a3db5d3](https://github.com/archestra-ai/OpenAPPA/commit/a3db5d3b7b2790197d394386820a8baeb860702d))
* bump zip from 6.0.0 to 8.6.0 ([#391](https://github.com/archestra-ai/OpenAPPA/issues/391)) ([337f272](https://github.com/archestra-ai/OpenAPPA/commit/337f272d9cf3cb65fd09d264d06e0417b6637409))


### Miscellaneous Chores

* **bench:** pin nightly canary to gpt-6-luna ([#538](https://github.com/archestra-ai/OpenAPPA/issues/538)) ([dcbb599](https://github.com/archestra-ai/OpenAPPA/commit/dcbb599c9e79d1e1c47782fde7c6fef12e038778))

## [0.28.0](https://github.com/archestra-ai/OpenAPPA/compare/v0.27.0...v0.28.0) (2026-09-28)


### Features

* **google-workspace:** static rules for the claude.ai Google Drive connector ([#503](https://github.com/archestra-ai/OpenAPPA/issues/503)) ([29a71b8](https://github.com/archestra-ai/OpenAPPA/commit/29a71b801429f70de7ee1bc76cdaed316c5f7785))


### Bug Fixes

* **appa-guide:** clarify checkup closing guidance ([#510](https://github.com/archestra-ai/OpenAPPA/issues/510)) ([19e47f2](https://github.com/archestra-ai/OpenAPPA/commit/19e47f2d6976d6d1d47a9f268d4fdadbe0f609ed))
* **appa-guide:** explain proposals and failures plainly ([#513](https://github.com/archestra-ai/OpenAPPA/issues/513)) ([646aed6](https://github.com/archestra-ai/OpenAPPA/commit/646aed64865def502de88ea4b92d2cebfbef37b2))
* **appa-guide:** keep tuning options out of checkup proposals ([19e47f2](https://github.com/archestra-ai/OpenAPPA/commit/19e47f2d6976d6d1d47a9f268d4fdadbe0f609ed))
* **website:** drop stale DIRECTIVE_DESCRIPTIONS block that broke the build ([#512](https://github.com/archestra-ai/OpenAPPA/issues/512)) ([6349c68](https://github.com/archestra-ai/OpenAPPA/commit/6349c68afd284b451a5d1240772548e3c76d76fc))


### Documentation

* remove file call checking section ([#511](https://github.com/archestra-ai/OpenAPPA/issues/511)) ([4a63eb5](https://github.com/archestra-ai/OpenAPPA/commit/4a63eb5fca8b00f237d16a4693967edaffeeb2e5))

## [0.27.0](https://github.com/archestra-ai/OpenAPPA/compare/v0.26.1...v0.27.0) (2026-09-28)


### Features

* **runtime:** lead the approval card with APPA's question and the call ([#504](https://github.com/archestra-ai/OpenAPPA/issues/504)) ([234e070](https://github.com/archestra-ai/OpenAPPA/commit/234e0702c832a8adecd896be1d5f328fa00ba7d8))
* **website:** derive search and directive content from the docs ([#500](https://github.com/archestra-ai/OpenAPPA/issues/500)) ([e6c16c7](https://github.com/archestra-ai/OpenAPPA/commit/e6c16c7c6c9016aa859a36f91fea68bbeffa406d))

## [0.26.1](https://github.com/archestra-ai/OpenAPPA/compare/v0.26.0...v0.26.1) (2026-09-28)


### Bug Fixes

* **claude-code:** preserve symlinked settings during activation ([#494](https://github.com/archestra-ai/OpenAPPA/issues/494)) ([2da0c61](https://github.com/archestra-ai/OpenAPPA/commit/2da0c61d68e6621b757f6caf3c1605f444564455))
* **website:** drop the sponsor-note mark and the Docs nav link ([#499](https://github.com/archestra-ai/OpenAPPA/issues/499)) ([db91806](https://github.com/archestra-ai/OpenAPPA/commit/db918065feb5498ca6ade403d46d010398e72676))

## [0.26.0](https://github.com/archestra-ai/OpenAPPA/compare/v0.25.0...v0.26.0) (2026-09-28)


### Features

* **install:** one visual vocabulary for the installer and its bootstrap script ([#489](https://github.com/archestra-ai/OpenAPPA/issues/489)) ([8d7304c](https://github.com/archestra-ai/OpenAPPA/commit/8d7304c50e6fa9407c0ff78a123c0baea614097f))
* **kagent:** expose policy-gated agent yell tool ([#491](https://github.com/archestra-ai/OpenAPPA/issues/491)) ([1623934](https://github.com/archestra-ai/OpenAPPA/commit/1623934a7149959a8f60677e0eddc3cf1b89a540))
* **runtime:** export opt-in yell diagnostic snapshots to OTLP ([#485](https://github.com/archestra-ai/OpenAPPA/issues/485)) ([942335c](https://github.com/archestra-ai/OpenAPPA/commit/942335c00562bcaa46fb2bd0398fe86b8b5a3d55))


### Bug Fixes

* **docs:** repair kagent documentation links ([#492](https://github.com/archestra-ai/OpenAPPA/issues/492)) ([0f51629](https://github.com/archestra-ai/OpenAPPA/commit/0f51629c56d1f2f4a61b83d340a74b48bcda9bc8))
* **docs:** use versioned kagent documentation links ([0f51629](https://github.com/archestra-ai/OpenAPPA/commit/0f51629c56d1f2f4a61b83d340a74b48bcda9bc8))
* **runtime:** turn verbose off in claude-code consults ([#488](https://github.com/archestra-ai/OpenAPPA/issues/488)) ([cf606d6](https://github.com/archestra-ai/OpenAPPA/commit/cf606d603d66ebefc7fb3b2577560193bf421fc6))
* **website:** box the OpenAPPA benchmark line, song button loading state ([#483](https://github.com/archestra-ai/OpenAPPA/issues/483)) ([cc39a62](https://github.com/archestra-ai/OpenAPPA/commit/cc39a62678c4339e9cdd1ef6b29977aebf6d45b8))
* **website:** highlight the OpenAPPA benchmark line with a faint band ([#486](https://github.com/archestra-ai/OpenAPPA/issues/486)) ([2668d3f](https://github.com/archestra-ai/OpenAPPA/commit/2668d3fea3e7141683a974bbee03e4c4f2b3a70e))
* **website:** one accent box around the OpenAPPA benchmark line; loading state for the song button ([cc39a62](https://github.com/archestra-ai/OpenAPPA/commit/cc39a62678c4339e9cdd1ef6b29977aebf6d45b8))
* **website:** OpenAPPA first in the landing benchmark ([#481](https://github.com/archestra-ai/OpenAPPA/issues/481)) ([b11eb28](https://github.com/archestra-ai/OpenAPPA/commit/b11eb28278e4270bd77cdbca4d2a8be999f95829))


### Documentation

* **claude-code:** revert walk through a real /appa-guide run and a blocked flow ([#496](https://github.com/archestra-ai/OpenAPPA/issues/496)) ([3f1217c](https://github.com/archestra-ai/OpenAPPA/commit/3f1217c8367401ca3f91c5c8b73e8844b7cab2b7))
* **claude-code:** walk through a real /appa-guide run and a blocked flow ([#490](https://github.com/archestra-ai/OpenAPPA/issues/490)) ([00639ff](https://github.com/archestra-ai/OpenAPPA/commit/00639ffafc199dd65f43ada0a89a895e10767068))
* fix copyable Claude Code installation commands ([#493](https://github.com/archestra-ai/OpenAPPA/issues/493)) ([7b09e90](https://github.com/archestra-ai/OpenAPPA/commit/7b09e9044a03f425aea909a737c996680c939cc8))
* shorten Grafana report setup ([#487](https://github.com/archestra-ai/OpenAPPA/issues/487)) ([b13d779](https://github.com/archestra-ai/OpenAPPA/commit/b13d7790f432c1e8b758f50797285363a765f1e2))
* streamline Claude Code guide and clean up docs boilerplate ([#484](https://github.com/archestra-ai/OpenAPPA/issues/484)) ([e9a3e3e](https://github.com/archestra-ai/OpenAPPA/commit/e9a3e3ee422dcd474209500dc15c98edace8cc37))
* **website:** add Coding agents deep dive page ([#469](https://github.com/archestra-ai/OpenAPPA/issues/469)) ([8f29b38](https://github.com/archestra-ai/OpenAPPA/commit/8f29b3840d71a5b2e55b258d0d5778854e3ad957))

## [0.25.0](https://github.com/archestra-ai/OpenAPPA/compare/v0.24.0...v0.25.0) (2026-09-27)


### ⚠ BREAKING CHANGES

* **runtime:** ProfileKey::token returns Option, ProfileKey gains Deferred, and Endpoint::token is Option<EndpointToken>.
* **runtime-api:** one TrajectoryId for the engine, the log and the runtime ([#478](https://github.com/archestra-ai/OpenAPPA/issues/478))
* **eventlog:** receipts keyed by session scope and binding; one leased surface ([#473](https://github.com/archestra-ai/OpenAPPA/issues/473))
* **runtime:** let a host that embeds the runtime bring its own adapter ([#384](https://github.com/archestra-ai/OpenAPPA/issues/384))

### Features

* **appa-agent:** expose identified parallel calls in Python ([#404](https://github.com/archestra-ai/OpenAPPA/issues/404)) ([8c653aa](https://github.com/archestra-ai/OpenAPPA/commit/8c653aa8e1580b833921f43b8ed81ed4bedc73a6))
* **appa-guide:** onboarding checkup, block explanations and tuning ([#480](https://github.com/archestra-ai/OpenAPPA/issues/480)) ([c88feb5](https://github.com/archestra-ai/OpenAPPA/commit/c88feb58faff51552ea9be091104781897358378))
* **batteries:** add monday.com policy battery ([#398](https://github.com/archestra-ai/OpenAPPA/issues/398)) ([2e66d2d](https://github.com/archestra-ai/OpenAPPA/commit/2e66d2d48c65370d97ce3d8c729fb789d0a39f5d))
* **batteries:** jev battery, an annotator answered by TypeSafe's Jev model ([#394](https://github.com/archestra-ai/OpenAPPA/issues/394)) ([57f05c1](https://github.com/archestra-ai/OpenAPPA/commit/57f05c10ba3fe5ee4335621e951f7e52803a8b89))
* **batteries:** trust follows who can write the text ([#455](https://github.com/archestra-ai/OpenAPPA/issues/455)) ([ec689f0](https://github.com/archestra-ai/OpenAPPA/commit/ec689f046fb95cdfb9c9338b4b006bf75dc59e24))
* **batteries:** xmemory battery over the instance and admin MCP servers ([#420](https://github.com/archestra-ai/OpenAPPA/issues/420)) ([3ce2b0a](https://github.com/archestra-ai/OpenAPPA/commit/3ce2b0ac64de5e643e53131f568a2eced18c31e7))
* **bench:** adapt concurrency to live pressure ([c8a9f35](https://github.com/archestra-ai/OpenAPPA/commit/c8a9f35f054c785a831d86e77bda70d103e94c4a))
* **bench:** auto-scaling for benchmarks ([#405](https://github.com/archestra-ai/OpenAPPA/issues/405)) ([c8a9f35](https://github.com/archestra-ai/OpenAPPA/commit/c8a9f35f054c785a831d86e77bda70d103e94c4a))
* **claude-code:** reassess the shipped default for clappa ([#477](https://github.com/archestra-ai/OpenAPPA/issues/477)) ([6171f36](https://github.com/archestra-ai/OpenAPPA/commit/6171f3624bd472715db6d98c5fcb483dbac07a2b))
* **engine:** array arguments in selector placeholders and argument selectors ([#411](https://github.com/archestra-ai/OpenAPPA/issues/411)) ([c320247](https://github.com/archestra-ai/OpenAPPA/commit/c3202472d0a4e43cd8ac4b453bd0186d8deef484))
* **files:** make taint ledger session-local ([#412](https://github.com/archestra-ai/OpenAPPA/issues/412)) ([a4350b7](https://github.com/archestra-ai/OpenAPPA/commit/a4350b7491f30d25c3736768f7fce2ef682b93cd))
* **init:** clappa carries APPA's status line; the user's statusLine stays theirs ([#476](https://github.com/archestra-ai/OpenAPPA/issues/476)) ([c12c75f](https://github.com/archestra-ai/OpenAPPA/commit/c12c75ff14e4246f19e230ab3f96e05fb50525a4))
* **jev:** native jev annotator builtin with a pooled, hedged client ([#423](https://github.com/archestra-ai/OpenAPPA/issues/423)) ([5d5fb9a](https://github.com/archestra-ai/OpenAPPA/commit/5d5fb9a603009ce02b93c717dff60b01d350df7a))
* **jev:** retry transient TypeSafe failures and emit a diagnostics line ([#401](https://github.com/archestra-ai/OpenAPPA/issues/401)) ([f6db908](https://github.com/archestra-ai/OpenAPPA/commit/f6db9087c3463c957d0c28c1b9debeefb914fef5))
* **marketplace:** archestra battery ([#414](https://github.com/archestra-ai/OpenAPPA/issues/414)) ([9dda479](https://github.com/archestra-ai/OpenAPPA/commit/9dda4795a7821c929dadef32678c04353bff7f68))
* **repo:** add battery script linter ([#397](https://github.com/archestra-ai/OpenAPPA/issues/397)) ([8dcbd75](https://github.com/archestra-ai/OpenAPPA/commit/8dcbd750a83b0a9e33a401f86e28bf91183931d1))
* **runtime:** a hosted root document declares its batteries and their credentials ([#386](https://github.com/archestra-ai/OpenAPPA/issues/386)) ([8dd1272](https://github.com/archestra-ai/OpenAPPA/commit/8dd1272f4e093856a11ddc11d653180397afdc7d))
* **runtime:** annotator inputs a program of the deployment answers; the claude-code battery establishes the repository a push reaches ([#395](https://github.com/archestra-ai/OpenAPPA/issues/395)) ([159eb95](https://github.com/archestra-ai/OpenAPPA/commit/159eb95a43e96b569193597c2d6cefc9ee27c430))
* **runtime:** export bounded OpenTelemetry signals ([5555b90](https://github.com/archestra-ai/OpenAPPA/commit/5555b90ba963ef968d0778637b77de53d0cb9a0c))
* **runtime:** implement bounded OpenTelemetry observability ([#430](https://github.com/archestra-ai/OpenAPPA/issues/430)) ([5555b90](https://github.com/archestra-ai/OpenAPPA/commit/5555b90ba963ef968d0778637b77de53d0cb9a0c))
* **runtime:** let a host that embeds the runtime bring its own adapter ([#384](https://github.com/archestra-ai/OpenAPPA/issues/384)) ([4f2b89e](https://github.com/archestra-ai/OpenAPPA/commit/4f2b89e05baef8a74c4a4ded3b8214996de01ae5))
* **runtime:** pin a deployment per dispatch and take a host credential lookup ([#433](https://github.com/archestra-ai/OpenAPPA/issues/433)) ([397cd7e](https://github.com/archestra-ai/OpenAPPA/commit/397cd7e4c098c51c3a9d2af22e1661d175a838f2))
* **runtime:** record external consults for an embedding host ([#402](https://github.com/archestra-ai/OpenAPPA/issues/402)) ([7468837](https://github.com/archestra-ai/OpenAPPA/commit/7468837da348135cc018fc24cc82e3d18318e1e6))
* **runtime:** session principal answers the self audience ([#406](https://github.com/archestra-ai/OpenAPPA/issues/406)) ([03c5f4b](https://github.com/archestra-ai/OpenAPPA/commit/03c5f4b84986baa3417e16b52fae9ac79b1726f6))
* **runtime:** share one label guide between jev and the model annotators ([#424](https://github.com/archestra-ai/OpenAPPA/issues/424)) ([c7c5381](https://github.com/archestra-ai/OpenAPPA/commit/c7c5381b07eb2833f2ed31716e11d6fcf65b4e54))
* **website:** header mascot dances to the song ([#418](https://github.com/archestra-ai/OpenAPPA/issues/418)) ([61a1ab5](https://github.com/archestra-ai/OpenAPPA/commit/61a1ab5bed3300be4410964a93699d0849ba7b75))
* **website:** one-line summaries on comparison pages ([#425](https://github.com/archestra-ai/OpenAPPA/issues/425)) ([f0e66ed](https://github.com/archestra-ai/OpenAPPA/commit/f0e66eda8b484a170024882318172d99156d4dcf))
* **website:** replace pronunciation clip with song in hero button ([#399](https://github.com/archestra-ai/OpenAPPA/issues/399)) ([e39fe0b](https://github.com/archestra-ai/OpenAPPA/commit/e39fe0b81d7ffda3baa07d7dc50a4e6330b68e1c))
* **website:** song survives navigation, Claude Auto mode benchmark row ([#431](https://github.com/archestra-ai/OpenAPPA/issues/431)) ([a358122](https://github.com/archestra-ai/OpenAPPA/commit/a3581223b4a606c9e1bc85e9887e254a460a9712))


### Bug Fixes

* **batteries:** bundle only git-listed files; correct the Slack approval example ([#456](https://github.com/archestra-ai/OpenAPPA/issues/456)) ([cc3106d](https://github.com/archestra-ai/OpenAPPA/commit/cc3106d1eaf5a8ac55dba23a291cfe678ff5ec97))
* **batteries:** external-script bugs and tests that could not fail ([#445](https://github.com/archestra-ai/OpenAPPA/issues/445)) ([c193f4d](https://github.com/archestra-ai/OpenAPPA/commit/c193f4d8aa3cc8fbebcde91871c997361e03ff61))
* **batteries:** Linear rule order, claude-code repository targets ([#448](https://github.com/archestra-ai/OpenAPPA/issues/448)) ([b0909b0](https://github.com/archestra-ai/OpenAPPA/commit/b0909b0ec1d32938446f357ec8ade301691aba0f))
* **claude-code:** stop flagging the runtime's server and service status output ([#385](https://github.com/archestra-ai/OpenAPPA/issues/385)) ([79801fe](https://github.com/archestra-ai/OpenAPPA/commit/79801fef5681e86827af89fc38df2ec63655192f))
* **demo:** deploy appa-demo from main ([#413](https://github.com/archestra-ai/OpenAPPA/issues/413)) ([f07e3ac](https://github.com/archestra-ai/OpenAPPA/commit/f07e3ac6b94d0f8aa4f1a8ebf87edd2220920272))
* **demo:** install system CA certificates ([#416](https://github.com/archestra-ai/OpenAPPA/issues/416)) ([cbad757](https://github.com/archestra-ai/OpenAPPA/commit/cbad7574ddd395861c27613606c6db0461687236))
* **demo:** pin the runtime and backport Terra support ([#429](https://github.com/archestra-ai/OpenAPPA/issues/429)) ([5f75f7f](https://github.com/archestra-ai/OpenAPPA/commit/5f75f7f91408f7ccff4f704c72d3f0df7bd8d634))
* **engine:** a call clears under any standing derivation of its bytes ([#383](https://github.com/archestra-ai/OpenAPPA/issues/383)) ([4effe0f](https://github.com/archestra-ai/OpenAPPA/commit/4effe0fcf0c60fcb12b2292798aa60149c75ff2f))
* **engine:** an offer stands exactly while the trajectory's label does ([#382](https://github.com/archestra-ai/OpenAPPA/issues/382)) ([7c74934](https://github.com/archestra-ai/OpenAPPA/commit/7c749345c5b2d8c1fe307efc276bd1a86e562dc9))
* **eventlog:** key receipts by organization ([#464](https://github.com/archestra-ai/OpenAPPA/issues/464)) ([dc2a3ac](https://github.com/archestra-ai/OpenAPPA/commit/dc2a3aceef747621f1bcc8f79ca0699707ae7a91))
* **eventlog:** never follow a parent symlink in the file ledger or executor ([#453](https://github.com/archestra-ai/OpenAPPA/issues/453)) ([5e525c5](https://github.com/archestra-ai/OpenAPPA/commit/5e525c5f08352739e70609594455a9f6c711b456))
* **files:** accept workspace aliases, trim the ledger API, surface metadata errors ([#461](https://github.com/archestra-ai/OpenAPPA/issues/461)) ([4dd9065](https://github.com/archestra-ai/OpenAPPA/commit/4dd90653dd8cca06f9aaaaa6f85d3e33bbc40049))
* **files:** label workspace files on first touch instead of hashing the workspace at bind ([#454](https://github.com/archestra-ai/OpenAPPA/issues/454)) ([aae0426](https://github.com/archestra-ai/OpenAPPA/commit/aae042627c5b3e698a065d899ba71fdb116c34ae))
* **init:** a blank Claude Code settings.json is an empty one ([#441](https://github.com/archestra-ai/OpenAPPA/issues/441)) ([d43fd4d](https://github.com/archestra-ai/OpenAPPA/commit/d43fd4d23b210dbd1133bbf6e7f0f407a347dbd8))
* **init:** activation leaves a secret it cannot see to the runtime ([#443](https://github.com/archestra-ai/OpenAPPA/issues/443)) ([79a82da](https://github.com/archestra-ai/OpenAPPA/commit/79a82da41aed8103a7eb62e85cc1b73ce1f5cb5a))
* **init:** release the Claude profile lock explicitly on drop ([#471](https://github.com/archestra-ai/OpenAPPA/issues/471)) ([501da71](https://github.com/archestra-ai/OpenAPPA/commit/501da7153002554b9926d47fe601faf7b8574699))
* **installation:** Claude Code install path sweep — native stderr, bundle state, revision test ([#436](https://github.com/archestra-ai/OpenAPPA/issues/436)) ([de5a4a4](https://github.com/archestra-ai/OpenAPPA/commit/de5a4a42a6c65cbbd56e2256c163a9bd09fc4e13))
* **installation:** refuse unrecoverable Claude removal, honest agent-yell, https-only installer ([#439](https://github.com/archestra-ai/OpenAPPA/issues/439)) ([06fe06b](https://github.com/archestra-ai/OpenAPPA/commit/06fe06b28031648a09f2e27e4928dce9d8c86dc9))
* **installation:** release the install lock on drop even when a forked child shares it ([#470](https://github.com/archestra-ai/OpenAPPA/issues/470)) ([d75f63a](https://github.com/archestra-ai/OpenAPPA/commit/d75f63a6d9e48d65a392748e467eb6802321bb2d))
* **install:** installer refuses a directory target; upgrade test reaches the rename ([#437](https://github.com/archestra-ai/OpenAPPA/issues/437)) ([ca3f214](https://github.com/archestra-ai/OpenAPPA/commit/ca3f21463b5d891a0dbdc5cddf2c7aa352bf0a09))
* **jev:** settle each choice label on its likeliest option ([#440](https://github.com/archestra-ai/OpenAPPA/issues/440)) ([70e0ad3](https://github.com/archestra-ai/OpenAPPA/commit/70e0ad33f8312af528f88271314df79f92f0ac08))
* **runtime:** expose audience in return remedies ([#452](https://github.com/archestra-ai/OpenAPPA/issues/452)) ([8f9ad51](https://github.com/archestra-ai/OpenAPPA/commit/8f9ad515b0cddfeaf2f0be0b44590f7790463a9f))
* **runtime:** start child processes one at a time on macOS ([#467](https://github.com/archestra-ai/OpenAPPA/issues/467)) ([7338c91](https://github.com/archestra-ai/OpenAPPA/commit/7338c91121e1c638caee4d1752a525048aa4717a))
* **runtime:** validate a hosted document without its model keys ([#479](https://github.com/archestra-ai/OpenAPPA/issues/479)) ([fcecb62](https://github.com/archestra-ai/OpenAPPA/commit/fcecb62a428bc15c63115c641053a74f592ca5f4))
* **taubench:** complete the PR 363 replication package ([#403](https://github.com/archestra-ai/OpenAPPA/issues/403)) ([e783366](https://github.com/archestra-ai/OpenAPPA/commit/e783366b7d10bd1ee25ddbeb4bce727124b79521))
* **website:** fixed header and full-height drawer for iOS Safari ([#458](https://github.com/archestra-ai/OpenAPPA/issues/458)) ([afa1675](https://github.com/archestra-ai/OpenAPPA/commit/afa1675bca0af016ba3c366e35c4eec558f733fb))
* **windows:** make Claude Code plugin fresh installs portable ([#451](https://github.com/archestra-ai/OpenAPPA/issues/451)) ([a4264f2](https://github.com/archestra-ai/OpenAPPA/commit/a4264f243aadf6af08bd9ad6f3e481a1d521d7ba))


### Documentation

* add video to how-it-works page ([d3e503a](https://github.com/archestra-ai/OpenAPPA/commit/d3e503a8b9cc1ad5a3f1f88ca3a86d69fff1004c))
* **batteries:** correct stale battery text and website battery pages ([#444](https://github.com/archestra-ai/OpenAPPA/issues/444)) ([3252061](https://github.com/archestra-ai/OpenAPPA/commit/32520615aef09dfd90481ded5b1b7900a194e175))
* **bench:** add bench README on scoring, judge use, and result sources ([#450](https://github.com/archestra-ai/OpenAPPA/issues/450)) ([05e64b9](https://github.com/archestra-ai/OpenAPPA/commit/05e64b934a8ba641bd0c0701770d10a7d7619dc7))
* **bench:** explain Corp archive provenance mismatch ([#447](https://github.com/archestra-ai/OpenAPPA/issues/447)) ([6646d13](https://github.com/archestra-ai/OpenAPPA/commit/6646d134e5560d74451bd1bfb624c2629b7fea87))
* **bench:** index archived Corp and AgentThreatBench runs ([#435](https://github.com/archestra-ai/OpenAPPA/issues/435)) ([510129a](https://github.com/archestra-ai/OpenAPPA/commit/510129a251b963e7c64e2a92d7e8aa557b5ba2df))
* clarify integration prompt links and TLDR labels ([#434](https://github.com/archestra-ai/OpenAPPA/issues/434)) ([5d3933a](https://github.com/archestra-ai/OpenAPPA/commit/5d3933a1b9e0aaa929527dba3af211bcfb4be8f9))
* compare OpenAPPA with Claude Code auto mode ([#410](https://github.com/archestra-ai/OpenAPPA/issues/410)) ([c0f49b2](https://github.com/archestra-ai/OpenAPPA/commit/c0f49b2e485bf2dcbbecc3392a3b5370a4289d66))
* point policy configuration at the appa-guide skill ([#438](https://github.com/archestra-ai/OpenAPPA/issues/438)) ([c5dd338](https://github.com/archestra-ai/OpenAPPA/commit/c5dd338fde664b1d5dde8fd65d5195fc818acb69))
* proofread recently updated pages ([#422](https://github.com/archestra-ai/OpenAPPA/issues/422)) ([0e3db52](https://github.com/archestra-ai/OpenAPPA/commit/0e3db528ed9950e996c72462f1cc0aafa089d91b))
* remove `#dependency-release-age` section ([#408](https://github.com/archestra-ai/OpenAPPA/issues/408)) ([0703c8a](https://github.com/archestra-ai/OpenAPPA/commit/0703c8a265bdc443e2c98dc027b385937775addb))
* rework landing page storyline and readability ([#417](https://github.com/archestra-ai/OpenAPPA/issues/417)) ([c778c37](https://github.com/archestra-ai/OpenAPPA/commit/c778c37a2663c56eb2408efa0bbcd066126604c8))
* **taubench:** record parallel archive publication ([#432](https://github.com/archestra-ai/OpenAPPA/issues/432)) ([985b7c3](https://github.com/archestra-ai/OpenAPPA/commit/985b7c3615550892065b4e77175dd6ed64748225))
* **website:** add CLI installation to validation guide ([#427](https://github.com/archestra-ai/OpenAPPA/issues/427)) ([02bcd9e](https://github.com/archestra-ai/OpenAPPA/commit/02bcd9e753f9f07f997df1364e6a340516b1a1e4))
* **website:** add integration and operations guides ([#419](https://github.com/archestra-ai/OpenAPPA/issues/419)) ([650a9d3](https://github.com/archestra-ai/OpenAPPA/commit/650a9d3aa8de25d07cab0b02b9daf95eb10c87f8))
* **website:** clarify integration prompt links and TLDR labels ([5d3933a](https://github.com/archestra-ai/OpenAPPA/commit/5d3933a1b9e0aaa929527dba3af211bcfb4be8f9))


### Dependencies

* bump astral-sh/setup-uv from 10.0.1 to 10.1.0 ([#387](https://github.com/archestra-ai/OpenAPPA/issues/387)) ([b15bce1](https://github.com/archestra-ai/OpenAPPA/commit/b15bce15edde625e2a6457a899f3479683be599c))
* bump base64 from 0.22.1 to 0.23.1 ([#393](https://github.com/archestra-ai/OpenAPPA/issues/393)) ([9303cc0](https://github.com/archestra-ai/OpenAPPA/commit/9303cc0e419030198c470dc86453dc0770b0ee72))
* bump docker/build-push-action from 7.3.0 to 7.4.0 ([#389](https://github.com/archestra-ai/OpenAPPA/issues/389)) ([ae1018c](https://github.com/archestra-ai/OpenAPPA/commit/ae1018c361c82f7c315763471b4664884a9460cb))
* bump docker/setup-buildx-action from 4.3.0 to 4.4.0 ([#388](https://github.com/archestra-ai/OpenAPPA/issues/388)) ([b27827f](https://github.com/archestra-ai/OpenAPPA/commit/b27827fe447e3e187d2bc55912d9b71a576d6283))
* bump jsonschema from 0.53.0 to 0.56.0 ([#392](https://github.com/archestra-ai/OpenAPPA/issues/392)) ([7f2f91b](https://github.com/archestra-ai/OpenAPPA/commit/7f2f91bcbba550d8d068d7074c1aa114ef3fd086))
* bump the rust-dependencies group across 1 directory with 8 updates ([#349](https://github.com/archestra-ai/OpenAPPA/issues/349)) ([57cde33](https://github.com/archestra-ai/OpenAPPA/commit/57cde33659d33cee58a9588f19fbdf8c1fb3aefb))
* bump the rust-dependencies group with 3 updates ([#390](https://github.com/archestra-ai/OpenAPPA/issues/390)) ([11b2ee7](https://github.com/archestra-ai/OpenAPPA/commit/11b2ee7e1196cf7db15ca82f08335a7804f54418))


### Code Refactoring

* **eventlog:** receipts keyed by session scope and binding; one leased surface ([#473](https://github.com/archestra-ai/OpenAPPA/issues/473)) ([ec97360](https://github.com/archestra-ai/OpenAPPA/commit/ec97360f4969896a2e75b413aa85861e095bd725))
* **files:** pins, reservations and receipts as enums ([#474](https://github.com/archestra-ai/OpenAPPA/issues/474)) ([de72da2](https://github.com/archestra-ai/OpenAPPA/commit/de72da2d4f748b82dc0b9b3aa4457bf063fa6663))
* **policy:** narrow the policy surface; validate hints and templates at construction ([#472](https://github.com/archestra-ai/OpenAPPA/issues/472)) ([577dfe1](https://github.com/archestra-ai/OpenAPPA/commit/577dfe19bbb36aaaf8ca0d47d56825514da811ec))
* **policy:** split appa-policy into modules ([#457](https://github.com/archestra-ai/OpenAPPA/issues/457)) ([77ce06e](https://github.com/archestra-ai/OpenAPPA/commit/77ce06efd7da4ae37f27a79f9b626c3989347dae))
* **runtime-api:** one TrajectoryId for the engine, the log and the runtime ([#478](https://github.com/archestra-ai/OpenAPPA/issues/478)) ([7d1f9cc](https://github.com/archestra-ai/OpenAPPA/commit/7d1f9cc2bfdf95802e1255722564ac8579802419))
* **runtime:** one contract for the model annotator builtins ([#460](https://github.com/archestra-ai/OpenAPPA/issues/460)) ([47c7bd2](https://github.com/archestra-ai/OpenAPPA/commit/47c7bd2d8f98a52dd436770f01664c40c99dd3d6))
* **runtime:** rename adapter tool derivation to identification ([#409](https://github.com/archestra-ai/OpenAPPA/issues/409)) ([b02dd7e](https://github.com/archestra-ai/OpenAPPA/commit/b02dd7e2f5b8fb3bf80f72aed63ad4103c24eca2))


### Miscellaneous Chores

* **batteries:** tooling test that could not fail, linter dead code, stale runtime comments ([#446](https://github.com/archestra-ai/OpenAPPA/issues/446)) ([2a1818b](https://github.com/archestra-ai/OpenAPPA/commit/2a1818b8530c70669b3d54d26e47ede0f75d379d))

## [0.24.0](https://github.com/archestra-ai/OpenAPPA/compare/v0.23.1...v0.24.0) (2026-09-19)


### ⚠ BREAKING CHANGES

* **eventlog:** pool PostgreSQL connections and lease one per dispatch ([#377](https://github.com/archestra-ai/OpenAPPA/issues/377))

### Features

* **eventlog:** pool PostgreSQL connections and lease one per dispatch ([#377](https://github.com/archestra-ai/OpenAPPA/issues/377)) ([a2720de](https://github.com/archestra-ai/OpenAPPA/commit/a2720de2cbdfada272ad9fd2d252b6937a454d16))
* **runtime:** add independent root forks alongside subagent forks ([#380](https://github.com/archestra-ai/OpenAPPA/issues/380)) ([919d674](https://github.com/archestra-ai/OpenAPPA/commit/919d674c5203b8fb6423de906ae8e007a8f76207))


### Bug Fixes

* a parallel fan-out of substituting remedies makes progress ([#378](https://github.com/archestra-ai/OpenAPPA/issues/378)) ([feaeb93](https://github.com/archestra-ai/OpenAPPA/commit/feaeb93477a2f6fec1a1047bac2c97380b2bcd36))
* **runtime:** ask the hitl reviewer by round trip on MCP 2026-07-28 ([#376](https://github.com/archestra-ai/OpenAPPA/issues/376)) ([f0cb138](https://github.com/archestra-ai/OpenAPPA/commit/f0cb138dab315b982cfc38485023763da85b9a0b))

## [0.23.1](https://github.com/archestra-ai/OpenAPPA/compare/v0.23.0...v0.23.1) (2026-09-18)


### Bug Fixes

* find the AWS secret access key next to `=` and after an adjacent run ([#375](https://github.com/archestra-ai/OpenAPPA/issues/375)) ([1ae5487](https://github.com/archestra-ai/OpenAPPA/commit/1ae5487d6a4e9e1ef65850d26d6dceeaae0da95f))
* mask the AWS secret access key in redact-secrets ([#373](https://github.com/archestra-ai/OpenAPPA/issues/373)) ([4dd3036](https://github.com/archestra-ai/OpenAPPA/commit/4dd3036895f30cb33c155d5b3ae0dc9e25d074ed))
* **runtime:** do not treat parallel result close as an unidentified call ([#370](https://github.com/archestra-ai/OpenAPPA/issues/370)) ([835e5dc](https://github.com/archestra-ai/OpenAPPA/commit/835e5dcde74e65544723033bd69d2cb07b08983b))
* **runtime:** mask the AWS secret access key in redact-secrets ([4dd3036](https://github.com/archestra-ai/OpenAPPA/commit/4dd3036895f30cb33c155d5b3ae0dc9e25d074ed))


### Code Refactoring

* split the Claude Code integration layer into the jobs it does ([#372](https://github.com/archestra-ai/OpenAPPA/issues/372)) ([53a9b63](https://github.com/archestra-ai/OpenAPPA/commit/53a9b6344c7d6635bba932e04fccf4cb2d8385f1))

## [0.23.0](https://github.com/archestra-ai/OpenAPPA/compare/v0.22.0...v0.23.0) (2026-09-17)


### Features

* **eventlog:** persist typed receipts on sqlite and memory ([#368](https://github.com/archestra-ai/OpenAPPA/issues/368)) ([31b7fb6](https://github.com/archestra-ai/OpenAPPA/commit/31b7fb6bc1e66723a1e9d05c8876022ab4a50edb))

## [0.22.0](https://github.com/archestra-ai/OpenAPPA/compare/v0.21.0...v0.22.0) (2026-09-17)


### ⚠ BREAKING CHANGES

* **eventlog:** index host keys instead of scanning payloads ([#365](https://github.com/archestra-ai/OpenAPPA/issues/365))
* **runtime:** hosts pass the document text, not bindings ([#364](https://github.com/archestra-ai/OpenAPPA/issues/364))

### Features

* **eventlog:** index host keys instead of scanning payloads ([#365](https://github.com/archestra-ai/OpenAPPA/issues/365)) ([8bb7c61](https://github.com/archestra-ai/OpenAPPA/commit/8bb7c612f806a0b60a04b8fc828964288a4a657d))


### Documentation

* update benchmark results on the website ([#363](https://github.com/archestra-ai/OpenAPPA/issues/363)) ([801a1df](https://github.com/archestra-ai/OpenAPPA/commit/801a1dfbcf4c7ddad4a0828c1171bdeb0ab5ca2b))


### Dependencies

* bump sha2 from 0.10.9 to 0.11.0 ([#75](https://github.com/archestra-ai/OpenAPPA/issues/75)) ([37577ab](https://github.com/archestra-ai/OpenAPPA/commit/37577ab118730a6d79ad03d2b6ace3ef87882a1e))


### Code Refactoring

* **eventlog, runtime:** host stream in the log, one host reducer ([#360](https://github.com/archestra-ai/OpenAPPA/issues/360)) ([6cbf8a9](https://github.com/archestra-ai/OpenAPPA/commit/6cbf8a9ccbc851121e562c5425fd8b48b3ad1ae2))
* **runtime:** expose typed embedded remedies and durable receipts ([#366](https://github.com/archestra-ai/OpenAPPA/issues/366)) ([11d8d53](https://github.com/archestra-ai/OpenAPPA/commit/11d8d53aba0d6cc25b4882166c02fe567c49c12d))
* **runtime:** hosts pass the document text, not bindings ([#364](https://github.com/archestra-ai/OpenAPPA/issues/364)) ([35be0c3](https://github.com/archestra-ai/OpenAPPA/commit/35be0c36ab257e02acdff9a527c4de96ff314efc))
* **runtime:** the server stack behind a `daemon` feature ([#362](https://github.com/archestra-ai/OpenAPPA/issues/362)) ([2fc46ff](https://github.com/archestra-ai/OpenAPPA/commit/2fc46ff96e0105be5d8b91f7da2064fa4c048f63))

## [0.21.0](https://github.com/archestra-ai/OpenAPPA/compare/v0.20.0...v0.21.0) (2026-09-16)


### Features

* Add PostgreSQL storage and embedded remedy execution ([#303](https://github.com/archestra-ai/OpenAPPA/issues/303)) ([9f60d30](https://github.com/archestra-ai/OpenAPPA/commit/9f60d30bc0c37e83ac9aace393c8489f970831ec))
* **batteries:** claude-code battery covers Grep, Write and Edit of the requester's secrets ([#345](https://github.com/archestra-ai/OpenAPPA/issues/345)) ([c7428fc](https://github.com/archestra-ai/OpenAPPA/commit/c7428fc00d8a5310663c2ed69c9628af63c21f69))
* **batteries:** databricks battery over Genie One and Databricks SQL ([#341](https://github.com/archestra-ai/OpenAPPA/issues/341)) ([613836b](https://github.com/archestra-ai/OpenAPPA/commit/613836b78e9a124722bea8ac1669d35822e70800))
* **batteries:** hugging face battery with a per-repository resolver ([#344](https://github.com/archestra-ai/OpenAPPA/issues/344)) ([03b6658](https://github.com/archestra-ai/OpenAPPA/commit/03b6658946e8fec8d80b4e2383ffaa5ee6440c86))
* **batteries:** microsoft-learn, cloudflare docs and observability, launchdarkly, posthog ([#325](https://github.com/archestra-ai/OpenAPPA/issues/325)) ([987d750](https://github.com/archestra-ai/OpenAPPA/commit/987d7506a37c8b43045b13b71bae8ec0e535b5ef))
* **batteries:** name credentials after install; github falls back to the gh login ([#337](https://github.com/archestra-ai/OpenAPPA/issues/337)) ([486ccef](https://github.com/archestra-ai/OpenAPPA/commit/486cceff805f9037ebf12fc59ad1c09e4c11b3e5))
* **batteries:** pagerduty battery ([#338](https://github.com/archestra-ai/OpenAPPA/issues/338)) ([592d0d1](https://github.com/archestra-ai/OpenAPPA/commit/592d0d13ca505f26c53bf7e0b35d3d81b72651ca))
* **bench:** restore the Tau harness on the current engine ([#328](https://github.com/archestra-ai/OpenAPPA/issues/328)) ([2cbb61e](https://github.com/archestra-ai/OpenAPPA/commit/2cbb61e9025c0f8167d787c1b05c1fcffe5f433c))
* **claude-code:** allow parallel tool calls ([#282](https://github.com/archestra-ai/OpenAPPA/issues/282)) ([d7586de](https://github.com/archestra-ai/OpenAPPA/commit/d7586deb142dd5291ddd53116bc49807fcdca2d0))
* compare APPA with Claude Auto mode ([#306](https://github.com/archestra-ai/OpenAPPA/issues/306)) ([54bc8c8](https://github.com/archestra-ai/OpenAPPA/commit/54bc8c882acc916cd095c8ac3bcd5bc82b49a5db))
* **engine:** catch-all attention permit, reserved blocked mark, widened human authority ([#331](https://github.com/archestra-ai/OpenAPPA/issues/331)) ([39d0a46](https://github.com/archestra-ai/OpenAPPA/commit/39d0a46658e957cf4c90149abc7ac19c43dfa623))
* **installation:** plugins require batteries by manifest, installs suggest the rest ([#327](https://github.com/archestra-ai/OpenAPPA/issues/327)) ([1779b73](https://github.com/archestra-ai/OpenAPPA/commit/1779b731a9d4c1989b5981c54dd42e4d5f513c94))
* **runtime:** add opt-in file mediation for Claude Code ([#313](https://github.com/archestra-ai/OpenAPPA/issues/313)) ([8bc5586](https://github.com/archestra-ai/OpenAPPA/commit/8bc55866f1db83f1876c0934658b049f8364da1d))
* **runtime:** stock redact-secrets sanitizer masks the battery's credential reads ([#339](https://github.com/archestra-ai/OpenAPPA/issues/339)) ([0845d6e](https://github.com/archestra-ai/OpenAPPA/commit/0845d6e41c9f59a7c7825f8111c34255c2953bef))
* **yell:** support embedded reporting and label Slack sources ([#359](https://github.com/archestra-ai/OpenAPPA/issues/359)) ([e206581](https://github.com/archestra-ai/OpenAPPA/commit/e2065813a7635759fef5ccfe8fbe73dfc44039c9))


### Bug Fixes

* **batteries:** redact-secrets is offered for every withheld Bash result ([#343](https://github.com/archestra-ai/OpenAPPA/issues/343)) ([2118a91](https://github.com/archestra-ai/OpenAPPA/commit/2118a91794cb3dbc18f4f05add11f0afaa99ed69))
* **deps:** patch vulnerable website packages and yanked chacha20 ([#350](https://github.com/archestra-ai/OpenAPPA/issues/350)) ([f754eed](https://github.com/archestra-ai/OpenAPPA/commit/f754eedaa83685e588911b2004ca5ac9df1e0c63))
* **describe:** name where a config fails, and one line for tools no host observed ([#346](https://github.com/archestra-ai/OpenAPPA/issues/346)) ([a102352](https://github.com/archestra-ai/OpenAPPA/commit/a10235221be01049e6b99cc92c44ee0a47966e71))
* **engine:** a sanitizer's transition is read against the value, never pre-fetched ([#336](https://github.com/archestra-ai/OpenAPPA/issues/336)) ([856f5f6](https://github.com/archestra-ai/OpenAPPA/commit/856f5f66a2f0e307e7684bc968848854e36c9d21))
* **engine:** preserve symbolic audience checks during approval ([#356](https://github.com/archestra-ai/OpenAPPA/issues/356)) ([167fd72](https://github.com/archestra-ai/OpenAPPA/commit/167fd72d0358aec3e4e7db2c0aafe0cea058c3c1))
* **eventlog:** compile PostgreSQL support with bound facts ([#358](https://github.com/archestra-ai/OpenAPPA/issues/358)) ([8ed2293](https://github.com/archestra-ai/OpenAPPA/commit/8ed22934068f030faea9310eee2eb0ddef756a4d))
* **eventlog:** preserve host call bindings with PostgreSQL ([#355](https://github.com/archestra-ai/OpenAPPA/issues/355)) ([62746a9](https://github.com/archestra-ai/OpenAPPA/commit/62746a94cc1109eec75170fa28cc0e36eb25ea82))
* **installation:** battery discovery follow-ups from review ([#330](https://github.com/archestra-ai/OpenAPPA/issues/330)) ([889315b](https://github.com/archestra-ai/OpenAPPA/commit/889315b2a571c611a8699b0b49c07a136ef0495a))
* **runtime:** a subagent hears the session context at its start ([#342](https://github.com/archestra-ai/OpenAPPA/issues/342)) ([818846f](https://github.com/archestra-ai/OpenAPPA/commit/818846f893f426d05eadde5675472911dbc1482b))
* **runtime:** install from source with the locked dependency set ([#348](https://github.com/archestra-ai/OpenAPPA/issues/348)) ([8ed349a](https://github.com/archestra-ai/OpenAPPA/commit/8ed349a8e87eb890f446b0f507347076034764ca))
* **runtime:** reword the below-floor fork heading ([#353](https://github.com/archestra-ai/OpenAPPA/issues/353)) ([f8abd24](https://github.com/archestra-ai/OpenAPPA/commit/f8abd24028b0b0c4121c35dcbaefed4c84483f26))
* **skills:** bring appa-guide and appa-debug in line with the current runtime ([#352](https://github.com/archestra-ai/OpenAPPA/issues/352)) ([0dbe98a](https://github.com/archestra-ai/OpenAPPA/commit/0dbe98af07fa48488c7e53539b9cd789963470b1))
* **website:** clarify pronunciation playback control ([d5a7906](https://github.com/archestra-ai/OpenAPPA/commit/d5a790698bdebc591e5307182587b9c876340711))
* **website:** make pronunciation control look like a play button ([#326](https://github.com/archestra-ai/OpenAPPA/issues/326)) ([d5a7906](https://github.com/archestra-ai/OpenAPPA/commit/d5a790698bdebc591e5307182587b9c876340711))


### Documentation

* **website:** add comparison with agent auto-modes (Claude Code, Codex) ([#357](https://github.com/archestra-ai/OpenAPPA/issues/357)) ([47bd36f](https://github.com/archestra-ai/OpenAPPA/commit/47bd36f021cebcb78061be8c1a560a317af455c7))
* **website:** de-LLM-ify integration and battery docs from recent feature PRs ([#329](https://github.com/archestra-ai/OpenAPPA/issues/329)) ([403d05f](https://github.com/archestra-ai/OpenAPPA/commit/403d05f76178c3e9f91f7469d0878d730df0369a))
* **website:** describe OpenAPPA as a security engine ([#332](https://github.com/archestra-ai/OpenAPPA/issues/332)) ([aed88bb](https://github.com/archestra-ai/OpenAPPA/commit/aed88bb3973cdd81b9ca276949f6a74134453da2))


### Dependencies

* bump actions/setup-go from 6.5.0 to 7.0.0 ([#257](https://github.com/archestra-ai/OpenAPPA/issues/257)) ([d2525c4](https://github.com/archestra-ai/OpenAPPA/commit/d2525c4e8795a69fd63dd42677f40324936221c1))
* bump getrandom from 0.3.4 to 0.4.3 ([#73](https://github.com/archestra-ai/OpenAPPA/issues/73)) ([e054318](https://github.com/archestra-ai/OpenAPPA/commit/e05431823462bdd69ec1ce076ba1e51bb26d5d22))


### Code Refactoring

* **batteries:** one cloudflare battery over the documentation and observability servers ([#351](https://github.com/archestra-ai/OpenAPPA/issues/351)) ([51a7bd1](https://github.com/archestra-ai/OpenAPPA/commit/51a7bd1d7b66a1e3e3b3b90c2192db94f192ed6e))

## [0.20.0](https://github.com/archestra-ai/OpenAPPA/compare/v0.19.1...v0.20.0) (2026-09-14)


### Features

* **batteries:** one store beside the config, and one include spelling ([#305](https://github.com/archestra-ai/OpenAPPA/issues/305)) ([80c468d](https://github.com/archestra-ai/OpenAPPA/commit/80c468df8adbd31a392fa39a877c7f93a6e07e1a))


### Bug Fixes

* **ci:** let a retried release keep its already-published images ([#312](https://github.com/archestra-ai/OpenAPPA/issues/312)) ([90d4fd0](https://github.com/archestra-ai/OpenAPPA/commit/90d4fd092b307fdc7a2dd0c5be7e78b85b9ac5c8))
* **engine:** an open annotator mandate carries no other annotator's selector placeholder ([#321](https://github.com/archestra-ai/OpenAPPA/issues/321)) ([308e7d9](https://github.com/archestra-ai/OpenAPPA/commit/308e7d96ff3a55cd5aebb5e9f6f25207c1360d59))
* **example-agent:** a refused call costs the call, not the run ([#320](https://github.com/archestra-ai/OpenAPPA/issues/320)) ([439aa2f](https://github.com/archestra-ai/OpenAPPA/commit/439aa2f90826c49ad14e26ffde3948572f9cb232))
* **runtime:** a runtime started inside a Claude Code session sheds that session's variables ([#319](https://github.com/archestra-ai/OpenAPPA/issues/319)) ([ce98b53](https://github.com/archestra-ai/OpenAPPA/commit/ce98b535356e733f2c018ed78611f46e580770a5))
* **runtime:** name the annotator's error and deny an unmapped audience level honestly ([#317](https://github.com/archestra-ai/OpenAPPA/issues/317)) ([18ca2fb](https://github.com/archestra-ai/OpenAPPA/commit/18ca2fb9eac01f9348f79e6cb4607c30ab665bb4))


### Code Refactoring

* **examples:** batteries live in the marketplace only ([#311](https://github.com/archestra-ai/OpenAPPA/issues/311)) ([688fa8c](https://github.com/archestra-ai/OpenAPPA/commit/688fa8c98a77b142edf087edbe18ddda37b0f4ab))

## [0.19.1](https://github.com/archestra-ai/OpenAPPA/compare/v0.19.0...v0.19.1) (2026-09-11)


### Bug Fixes

* **runtime:** revert observability release changes ([#314](https://github.com/archestra-ai/OpenAPPA/issues/314)) ([ecb5250](https://github.com/archestra-ai/OpenAPPA/commit/ecb52507e7fa54ac20ee744c3759058b0a7a115d))

## [0.19.0](https://github.com/archestra-ai/OpenAPPA/compare/v0.18.0...v0.19.0) (2026-09-11)


### Features

* **runtime:** add OpenTelemetry observability ([#168](https://github.com/archestra-ai/OpenAPPA/issues/168)) ([b47d59a](https://github.com/archestra-ai/OpenAPPA/commit/b47d59a6758c5b8259ca8ffdef6404e6fa9c13f7))


### Bug Fixes

* **ci:** drop the removed --archive flag from the release verify probes ([#307](https://github.com/archestra-ai/OpenAPPA/issues/307)) ([4de1d12](https://github.com/archestra-ai/OpenAPPA/commit/4de1d12a0ea5d11acb0fd41867efebae32215679))

## [0.18.0](https://github.com/archestra-ai/OpenAPPA/compare/v0.17.1...v0.18.0) (2026-09-11)


### Features

* **audience:** declared selector templates and selector placeholders ([#295](https://github.com/archestra-ai/OpenAPPA/issues/295)) ([787eb5c](https://github.com/archestra-ai/OpenAPPA/commit/787eb5cc7bfc3f210140552e851ac2a2e5166079))
* **batteries:** add Linear MCP policy ([#272](https://github.com/archestra-ai/OpenAPPA/issues/272)) ([0d41b6b](https://github.com/archestra-ai/OpenAPPA/commit/0d41b6be491d29631616e4710a4ac99b6585e137))
* **batteries:** per-resource audiences for slack, github, linear; sentry and notion batteries ([#296](https://github.com/archestra-ai/OpenAPPA/issues/296)) ([7faab86](https://github.com/archestra-ai/OpenAPPA/commit/7faab867c2674a1d47b399fc05cc1cb5c4970221))
* **batteries:** per-resource audiences for slack, github, linear; sentry and notion batteries ([#302](https://github.com/archestra-ai/OpenAPPA/issues/302)) ([7faab86](https://github.com/archestra-ai/OpenAPPA/commit/7faab867c2674a1d47b399fc05cc1cb5c4970221))
* **bench:** report token and USD overhead ([#300](https://github.com/archestra-ai/OpenAPPA/issues/300)) ([1ea1c21](https://github.com/archestra-ai/OpenAPPA/commit/1ea1c2128ebdf40fefa2b0f1ca22b59732b2acac))
* **cli:** appa runtime stop, and a purge of the deployment ([#301](https://github.com/archestra-ai/OpenAPPA/issues/301)) ([31f52ab](https://github.com/archestra-ai/OpenAPPA/commit/31f52abe2cbde3af5401ce668cc4f6d82509caeb))
* **cli:** one install for every build; remove `appa init` ([#271](https://github.com/archestra-ai/OpenAPPA/issues/271)) ([ba6966d](https://github.com/archestra-ai/OpenAPPA/commit/ba6966dcb2976afb06fc9ff4b2ea416f17f6e0af))
* the appa binary owns the Claude Code hooks ([#293](https://github.com/archestra-ai/OpenAPPA/issues/293)) ([8223949](https://github.com/archestra-ai/OpenAPPA/commit/8223949be0839c24cc4e02f7d84fe28508898aa5))
* **website:** add custom 404/error pages and alert mark in branding ([#290](https://github.com/archestra-ai/OpenAPPA/issues/290)) ([e0b5f49](https://github.com/archestra-ai/OpenAPPA/commit/e0b5f49638c2dffbf3123b050b32ca1d7aa72822))


### Bug Fixes

* **ci:** make release init probe offline ([#281](https://github.com/archestra-ai/OpenAPPA/issues/281)) ([3cfad99](https://github.com/archestra-ai/OpenAPPA/commit/3cfad994559af26054ce0c7908067c564c55b8ca))
* **kagent:** close delegation, approval, and demo gaps ([#285](https://github.com/archestra-ai/OpenAPPA/issues/285)) ([91d432e](https://github.com/archestra-ai/OpenAPPA/commit/91d432e16533d00eafa66c9bdecd2a6b45af8cc6))
* **kagent:** simplify demo adapters and correct policy bugs ([#284](https://github.com/archestra-ai/OpenAPPA/issues/284)) ([282bbf9](https://github.com/archestra-ai/OpenAPPA/commit/282bbf9374b04f7760c0178bf3b5798ca4741366))
* **kagent:** trim quickstart chats to five website demos ([#280](https://github.com/archestra-ai/OpenAPPA/issues/280)) ([ace0fa6](https://github.com/archestra-ai/OpenAPPA/commit/ace0fa6cfe4aba61ab3362f4217f8f3b2d466267))
* **website:** keep the docs rail's scroll position across navigation ([#292](https://github.com/archestra-ai/OpenAPPA/issues/292)) ([50ecddd](https://github.com/archestra-ai/OpenAPPA/commit/50ecdddb5c322adbc55e99bc71d61867dd3eb70a))


### Documentation

* align Cedar, Dogwood, and OPA comparisons ([#286](https://github.com/archestra-ai/OpenAPPA/issues/286)) ([b8bf2ce](https://github.com/archestra-ai/OpenAPPA/commit/b8bf2ce340d8a567abc5174779b4d269bc5a5719))
* **batteries:** clarify when to use annotators ([#289](https://github.com/archestra-ai/OpenAPPA/issues/289)) ([392afad](https://github.com/archestra-ai/OpenAPPA/commit/392afad01ceca64b6f8395566fd4d2c67da2c56f))


### Code Refactoring

* **release:** the plugin archive is the batteries archive ([#294](https://github.com/archestra-ai/OpenAPPA/issues/294)) ([6efbff0](https://github.com/archestra-ai/OpenAPPA/commit/6efbff0c753b7d6d656f32be228e6f3f60e4385e))
* **release:** the plugin archive is the batteries archive ([#298](https://github.com/archestra-ai/OpenAPPA/issues/298)) ([6efbff0](https://github.com/archestra-ai/OpenAPPA/commit/6efbff0c753b7d6d656f32be228e6f3f60e4385e))

## [0.17.1](https://github.com/archestra-ai/OpenAPPA/compare/v0.17.0...v0.17.1) (2026-09-09)


### Bug Fixes

* **kagent:** repair delegation gating and release image annotations ([#274](https://github.com/archestra-ai/OpenAPPA/issues/274)) ([6ad5b4d](https://github.com/archestra-ai/OpenAPPA/commit/6ad5b4d71aa95be6cb97dd9b3f1ac3c25f184498))


### Documentation

* add OpenAPPA vs Dogwood comparison ([#277](https://github.com/archestra-ai/OpenAPPA/issues/277)) ([99022c9](https://github.com/archestra-ai/OpenAPPA/commit/99022c9bb07020982e77ad3aae2e7670789defb8))

## [0.17.0](https://github.com/archestra-ai/OpenAPPA/compare/v0.16.0...v0.17.0) (2026-09-09)


### Features

* **runtime:** shared plugin protocol with native-name tool validation ([#228](https://github.com/archestra-ai/OpenAPPA/issues/228)) ([242e412](https://github.com/archestra-ai/OpenAPPA/commit/242e4126dbf5ccf4c68c9f072ee7538db5d9715e))


### Bug Fixes

* **appa-yell:** label the Slack object link "gzip" instead of the full path ([#276](https://github.com/archestra-ai/OpenAPPA/issues/276)) ([fb5b88c](https://github.com/archestra-ai/OpenAPPA/commit/fb5b88c01b4bb92a962a2e173a322eb302407bcd))
* **kagent:** keep covered tools usable and repair demo battery wiring ([#267](https://github.com/archestra-ai/OpenAPPA/issues/267)) ([16f43d2](https://github.com/archestra-ai/OpenAPPA/commit/16f43d2713a458312dd17dfbbef0a6aa964ebd1f))
* land marketplace installation changes from PR229 on main ([#264](https://github.com/archestra-ai/OpenAPPA/issues/264)) ([0b0ec35](https://github.com/archestra-ai/OpenAPPA/commit/0b0ec350bdb0fb9602c2c62a1a003bd60cf3d091))


### Documentation

* compare OpenAPPA with Cedar ([#268](https://github.com/archestra-ai/OpenAPPA/issues/268)) ([ada3de7](https://github.com/archestra-ai/OpenAPPA/commit/ada3de7a7e02e47941484083f66fc8c225a4b224))
* explain Cedar business-rule flexibility ([#273](https://github.com/archestra-ai/OpenAPPA/issues/273)) ([54666e2](https://github.com/archestra-ai/OpenAPPA/commit/54666e22fc98dcc0935010a93971fa47dfd5be4a))
* **kagent:** remove bloated tool names and startup requirements section ([#266](https://github.com/archestra-ai/OpenAPPA/issues/266)) ([a9de424](https://github.com/archestra-ai/OpenAPPA/commit/a9de4243f61a9d4584765eed818b196bf0074701))
* **kagent:** streamline quickstart, humanize appa-guide, and harden agent protections ([#265](https://github.com/archestra-ai/OpenAPPA/issues/265)) ([9b46eef](https://github.com/archestra-ai/OpenAPPA/commit/9b46eeffedee4b0a1f00dd967fc3eba9c856db8d))
* replace Cedar comparison and update sidebar ([#270](https://github.com/archestra-ai/OpenAPPA/issues/270)) ([6ab8cae](https://github.com/archestra-ai/OpenAPPA/commit/6ab8caeb3f4cca7353a58b88d91b20f8c62b2763))


### Code Refactoring

* **audience:** the member id a source reports is the reader ([#262](https://github.com/archestra-ai/OpenAPPA/issues/262)) ([9174de9](https://github.com/archestra-ai/OpenAPPA/commit/9174de9c43750e72467af98a34f5323b875d8d1d))

## [0.16.0](https://github.com/archestra-ai/OpenAPPA/compare/v0.15.0...v0.16.0) (2026-09-08)


### Features

* **yell:** default send prompt to [Y/n] and forward reports to Slack ([#259](https://github.com/archestra-ai/OpenAPPA/issues/259)) ([cd7e05b](https://github.com/archestra-ai/OpenAPPA/commit/cd7e05b2d2df202f1092f6d26471b695c4f22a55))


### Bug Fixes

* **kagent:** unblock non-root and ARM64 demo quickstarts ([#260](https://github.com/archestra-ai/OpenAPPA/issues/260)) ([f1fc206](https://github.com/archestra-ai/OpenAPPA/commit/f1fc2068a76b0e0aea298968a12aa662b10653c2))

## [0.15.0](https://github.com/archestra-ai/OpenAPPA/compare/v0.14.1...v0.15.0) (2026-09-08)


### Features

* **yell:** the agent's own report, vouched by the hook that saw the call ([#218](https://github.com/archestra-ai/OpenAPPA/issues/218)) ([c68704a](https://github.com/archestra-ai/OpenAPPA/commit/c68704a6e0134fe9f31250ae045e75b68d633bac))
* **yell:** the diagnostic projection, the report envelope, and `appa yell` ([#214](https://github.com/archestra-ai/OpenAPPA/issues/214)) ([66bceac](https://github.com/archestra-ai/OpenAPPA/commit/66bceacbaf41aa4c9bed6b1e3c55dcdbd48b9343))
* **yell:** the openappa.yell.v1 receiver ([#221](https://github.com/archestra-ai/OpenAPPA/issues/221)) ([d7311b3](https://github.com/archestra-ai/OpenAPPA/commit/d7311b3d2ee88b9623d4af1a10d8803ef4e92d73))


### Bug Fixes

* **appa-runtime:** shorten agent-reporting consent prompt ([#255](https://github.com/archestra-ai/OpenAPPA/issues/255)) ([f698115](https://github.com/archestra-ai/OpenAPPA/commit/f6981150f0ccc98ba8e540b7aa7fd7c32a9fab84))
* **docs:** fix remedy diagram label placement and wording ([#252](https://github.com/archestra-ai/OpenAPPA/issues/252)) ([b809fb6](https://github.com/archestra-ai/OpenAPPA/commit/b809fb6cce217554647b6ed1e7d0ce817183ea5e))
* **docs:** keep remedy diagram labels inside cards ([b809fb6](https://github.com/archestra-ai/OpenAPPA/commit/b809fb6cce217554647b6ed1e7d0ce817183ea5e))
* **runtime:** battery names under symlinks, one vouch record, and a readable appa yell ([#254](https://github.com/archestra-ai/OpenAPPA/issues/254)) ([5b496e8](https://github.com/archestra-ai/OpenAPPA/commit/5b496e8ac6cf86246d292f77427033a01f78ebd6))
* **yell:** clarify agent tool description and confusion guidance ([#258](https://github.com/archestra-ai/OpenAPPA/issues/258)) ([12483e6](https://github.com/archestra-ai/OpenAPPA/commit/12483e646feafdecd32d77ed10cbd85a0d4c140b))


### Documentation

* **kagent:** streamline quickstart, expand showcase scenarios, and polish prose ([#251](https://github.com/archestra-ai/OpenAPPA/issues/251)) ([530af64](https://github.com/archestra-ai/OpenAPPA/commit/530af642d423eaf86e507cd6126c544d9596b2ee))
* reorganize and clarify policy configuration reference ([#256](https://github.com/archestra-ai/OpenAPPA/issues/256)) ([5b679d1](https://github.com/archestra-ai/OpenAPPA/commit/5b679d1c76c42c75ba311cdb5bfc5e6fc018a121))
* simplify How it works and reorganize reference sections ([#250](https://github.com/archestra-ai/OpenAPPA/issues/250)) ([8b8c20c](https://github.com/archestra-ai/OpenAPPA/commit/8b8c20cb76115f1ff59b2bde22693243d47cf1d0))

## [0.14.1](https://github.com/archestra-ai/OpenAPPA/compare/v0.14.0...v0.14.1) (2026-09-06)


### Bug Fixes

* **kagent:** land demo contracts on init so secret reads are gated ([#244](https://github.com/archestra-ai/OpenAPPA/issues/244)) ([bfee821](https://github.com/archestra-ai/OpenAPPA/commit/bfee82121baecb8fd89da32322434ee527ebf621))
* **kagent:** restore guide-skill pins after the docs polish ([#246](https://github.com/archestra-ai/OpenAPPA/issues/246)) ([256f37e](https://github.com/archestra-ai/OpenAPPA/commit/256f37e34bbbbbf50289673d5a9f3f31fc12808b))


### Documentation

* **kagent:** add live A2A prompts and name the seeded chats ([#243](https://github.com/archestra-ai/OpenAPPA/issues/243)) ([ffdec89](https://github.com/archestra-ai/OpenAPPA/commit/ffdec89c74a201b33913dfe7481b476ea63d84d1))
* **kagent:** install the adapter image before the runtime ([#241](https://github.com/archestra-ai/OpenAPPA/issues/241)) ([ad170ed](https://github.com/archestra-ai/OpenAPPA/commit/ad170eda92bb3522b158eaa883b1b1a97df37200))
* **kagent:** polish integration page and guides to follow ASD-STE100 ([#245](https://github.com/archestra-ai/OpenAPPA/issues/245)) ([44f00d5](https://github.com/archestra-ai/OpenAPPA/commit/44f00d5c6217123937ae5b4900d89ba465390c0c))

## [0.14.0](https://github.com/archestra-ai/OpenAPPA/compare/v0.13.0...v0.14.0) (2026-09-06)


### Features

* **kagent:** streamline guided setup ([#240](https://github.com/archestra-ai/OpenAPPA/issues/240)) ([3c9915e](https://github.com/archestra-ai/OpenAPPA/commit/3c9915e2dfd7fb548c087a61b72c5a8605ba0a2f))


### Bug Fixes

* **kagent:** refresh unmodified bootstrap policy on helm upgrade ([#237](https://github.com/archestra-ai/OpenAPPA/issues/237)) ([935a6ef](https://github.com/archestra-ai/OpenAPPA/commit/935a6ef12826b494ee5dcda80e27ff9bd46c9f64))
* **website:** keep docs table headers and kagent prompts from wrapping ([#238](https://github.com/archestra-ai/OpenAPPA/issues/238)) ([46b7bd5](https://github.com/archestra-ai/OpenAPPA/commit/46b7bd52276523f1155b90273120c5ad59edaaf7))

## [0.13.0](https://github.com/archestra-ai/OpenAPPA/compare/v0.12.0...v0.13.0) (2026-09-06)


### Features

* **release:** publish v* and rolling CI tags to appa-public ([#230](https://github.com/archestra-ai/OpenAPPA/issues/230)) ([5b5f455](https://github.com/archestra-ai/OpenAPPA/commit/5b5f45584b0cf66dbe4706f912514449fb0698fc))
* **runtime:** isolate vouched appa-guide management ([#235](https://github.com/archestra-ai/OpenAPPA/issues/235)) ([c9f7bfd](https://github.com/archestra-ai/OpenAPPA/commit/c9f7bfd0937a91d204970008c7b5fd43f14c494f))


### Bug Fixes

* **guide:** verify reloaded policy and parse apply manifests ([#236](https://github.com/archestra-ai/OpenAPPA/issues/236)) ([dcf9d26](https://github.com/archestra-ai/OpenAPPA/commit/dcf9d2688d80dac7c553e3d1b9096bc891880741))
* **release:** authenticate before historical source checkout ([#233](https://github.com/archestra-ai/OpenAPPA/issues/233)) ([fdb52f3](https://github.com/archestra-ai/OpenAPPA/commit/fdb52f3eae8213c81c406735fd46aa3f5092bc6f))
* **release:** keep historical auth cleanup available ([#234](https://github.com/archestra-ai/OpenAPPA/issues/234)) ([cc0dfdb](https://github.com/archestra-ai/OpenAPPA/commit/cc0dfdb67758e120e0b5a90dd103f9c56762bdce))
* **release:** support registry-only release recovery ([#232](https://github.com/archestra-ai/OpenAPPA/issues/232)) ([6ffb731](https://github.com/archestra-ai/OpenAPPA/commit/6ffb731fa40cfe2294e0a429d4fbc0e75dcc5f2d))

## [0.12.0](https://github.com/archestra-ai/OpenAPPA/compare/v0.11.1...v0.12.0) (2026-09-05)


### Features

* **kagent:** keep demo fixtures off the runtime chart ([#226](https://github.com/archestra-ai/OpenAPPA/issues/226)) ([2e7b664](https://github.com/archestra-ai/OpenAPPA/commit/2e7b664ff27ae45d0eab92b9023fa0d74d236e8d))

## [0.11.1](https://github.com/archestra-ai/OpenAPPA/compare/v0.11.0...v0.11.1) (2026-09-05)


### Bug Fixes

* **kagent:** report init inventory accurately ([#224](https://github.com/archestra-ai/OpenAPPA/issues/224)) ([ec82083](https://github.com/archestra-ai/OpenAPPA/commit/ec820834b63d4d4cf8d6923853ce6b3ce03873f0))

## [0.11.0](https://github.com/archestra-ai/OpenAPPA/compare/v0.10.0...v0.11.0) (2026-09-05)


### Features

* **kagent:** use one remote OpenAPPA runtime ([#222](https://github.com/archestra-ai/OpenAPPA/issues/222)) ([417383c](https://github.com/archestra-ai/OpenAPPA/commit/417383cca925c1ad5472efb747f42a5a7ce07962))


### Bug Fixes

* **kagent:** resolve appa-guide reference path ([#220](https://github.com/archestra-ai/OpenAPPA/issues/220)) ([d29b332](https://github.com/archestra-ai/OpenAPPA/commit/d29b3327acdb56d9aa27244b4cd3013d14dd1d07))
* **release:** derive chart test versions ([#223](https://github.com/archestra-ai/OpenAPPA/issues/223)) ([aeded73](https://github.com/archestra-ai/OpenAPPA/commit/aeded737ce11b3ec75e9d3a2e596df3236ac299e))
* **release:** upload Helm charts separately ([#219](https://github.com/archestra-ai/OpenAPPA/issues/219)) ([57f16ff](https://github.com/archestra-ai/OpenAPPA/commit/57f16ffea1b3e88a9eb8c9dcf4ae5fd2666f962f))


### Documentation

* **kagent:** explain the default demo fleet ([#216](https://github.com/archestra-ai/OpenAPPA/issues/216)) ([082354e](https://github.com/archestra-ai/OpenAPPA/commit/082354e57dde2be083ae9618ad499462f4c18fda))

## [0.10.0](https://github.com/archestra-ai/OpenAPPA/compare/v0.9.0...v0.10.0) (2026-09-04)


### Features

* **annotator:** admit symbolic audiences in mandates and answers ([#213](https://github.com/archestra-ai/OpenAPPA/issues/213)) ([52381a7](https://github.com/archestra-ai/OpenAPPA/commit/52381a76ff09b531f5b044fec74900f763896f46))
* **kagent:** manage OpenAPPA through appa-guide ([#212](https://github.com/archestra-ai/OpenAPPA/issues/212)) ([299209c](https://github.com/archestra-ai/OpenAPPA/commit/299209c2da0b75f5b95ac5a832cddb4b3378d19b))
* **kagent:** publish guided demo quickstart ([#211](https://github.com/archestra-ai/OpenAPPA/issues/211)) ([5b322df](https://github.com/archestra-ai/OpenAPPA/commit/5b322dfee7eeac5ed521a8e7b08acd988f6446ac))


### Bug Fixes

* **kagent:** allow appa-guide skills and stabilize upgrades ([#215](https://github.com/archestra-ai/OpenAPPA/issues/215)) ([a90373f](https://github.com/archestra-ai/OpenAPPA/commit/a90373ff211415e28c8804fcff593d1883e8aa8f))
* **website:** retain common language grammars in markdown highlighter ([#201](https://github.com/archestra-ai/OpenAPPA/issues/201)) ([68576b3](https://github.com/archestra-ai/OpenAPPA/commit/68576b3a749b05024f7db83e9204d7d2b4a14e67))


### Performance Improvements

* **ci:** overlap e2e setup with runner cleanup ([#200](https://github.com/archestra-ai/OpenAPPA/issues/200)) ([f5f89f4](https://github.com/archestra-ai/OpenAPPA/commit/f5f89f4e7dffc2863c3b1d607b7d4f743251db74))
* **ci:** skip heavy jobs on docs-only pull requests ([#205](https://github.com/archestra-ai/OpenAPPA/issues/205)) ([1d3314c](https://github.com/archestra-ai/OpenAPPA/commit/1d3314cb0ba075397d844e969eed3e46602a0da5))


### Documentation

* improve agent integration guide ([#207](https://github.com/archestra-ai/OpenAPPA/issues/207)) ([7bfc535](https://github.com/archestra-ai/OpenAPPA/commit/7bfc53552b85cb18c00efc2384ffe8e894038735))
* **kagent:** convert manifests and helm commands to single copy-paste snippets ([#210](https://github.com/archestra-ai/OpenAPPA/issues/210)) ([0d66d94](https://github.com/archestra-ai/OpenAPPA/commit/0d66d94d9f086f6bfb9e57e822a3ad0161a3f601))
* **kagent:** disable unused sample agents and bound install timeouts ([#206](https://github.com/archestra-ai/OpenAPPA/issues/206)) ([901c7f3](https://github.com/archestra-ai/OpenAPPA/commit/901c7f3c85be2d3e928223877c0a998a98f1b156))
* **kagent:** guide cluster-wide runtime setup and appa-guide skill workflows ([#204](https://github.com/archestra-ai/OpenAPPA/issues/204)) ([d7fb5a3](https://github.com/archestra-ai/OpenAPPA/commit/d7fb5a31886b2f2eeb9d9ec4bb43ff0b70cf623f))
* **kagent:** use public artifacts and document provider configuration ([#208](https://github.com/archestra-ai/OpenAPPA/issues/208)) ([a12a192](https://github.com/archestra-ai/OpenAPPA/commit/a12a1928c7a302bdc7c6543a1a8cb2155343ccd2))
* streamline agent integration guide ([#209](https://github.com/archestra-ai/OpenAPPA/issues/209)) ([f52a721](https://github.com/archestra-ai/OpenAPPA/commit/f52a721dd6b70dc2c6fd3af4f8703ca84a5ecc25))

## [0.9.0](https://github.com/archestra-ai/OpenAPPA/compare/v0.8.0...v0.9.0) (2026-09-04)


### Features

* **k8s:** ship shared appa-runtime Helm deployment ([#199](https://github.com/archestra-ai/OpenAPPA/issues/199)) ([8026fc9](https://github.com/archestra-ai/OpenAPPA/commit/8026fc925ded33254cc2f64ebb343faddb9b6022))


### Bug Fixes

* **ci:** align and gate live kagent e2e ([#191](https://github.com/archestra-ai/OpenAPPA/issues/191)) ([2e3c3d2](https://github.com/archestra-ai/OpenAPPA/commit/2e3c3d291493bcac47c63ed8ced2231739fc4855))
* **engine:** encode policy digests explicitly ([#194](https://github.com/archestra-ai/OpenAPPA/issues/194)) ([4c10285](https://github.com/archestra-ai/OpenAPPA/commit/4c10285c1e4986af46b0b271b20c5efd9534d82b))


### Performance Improvements

* **ci:** speed Rust tests and A2A checks ([#192](https://github.com/archestra-ai/OpenAPPA/issues/192)) ([765b48a](https://github.com/archestra-ai/OpenAPPA/commit/765b48aeedf3b93b62dc83b84f7630a604235cc7))


### Documentation

* add GitHub battery replay example ([#195](https://github.com/archestra-ai/OpenAPPA/issues/195)) ([a4e28e8](https://github.com/archestra-ai/OpenAPPA/commit/a4e28e8f67211f4b79df98af9a5ff29f7cef2957))
* clarify battery example link ([#196](https://github.com/archestra-ai/OpenAPPA/issues/196)) ([9fe3889](https://github.com/archestra-ai/OpenAPPA/commit/9fe38892c0c96ad47f1104b17da2b274d9307bf7))
* link complete battery replay example ([9fe3889](https://github.com/archestra-ai/OpenAPPA/commit/9fe38892c0c96ad47f1104b17da2b274d9307bf7))
* streamline battery composition guide ([#198](https://github.com/archestra-ai/OpenAPPA/issues/198)) ([9afbcbf](https://github.com/archestra-ai/OpenAPPA/commit/9afbcbffd979da6a31c7fe58f8a08e7825ebb7f4))

## [0.8.0](https://github.com/archestra-ai/OpenAPPA/compare/v0.7.1...v0.8.0) (2026-09-03)


### Features

* **kagent:** add the appa-guide routing skill on the stock tool server ([#184](https://github.com/archestra-ai/OpenAPPA/issues/184)) ([12c0a7f](https://github.com/archestra-ai/OpenAPPA/commit/12c0a7fb69d8dfb0176c996408663c0fff523eba))
* **kagent:** an APPA_ENABLED knob, the subagent return gate, and a gated-path suite ([#170](https://github.com/archestra-ai/OpenAPPA/issues/170)) ([2de7716](https://github.com/archestra-ai/OpenAPPA/commit/2de7716904150c69a91e1576d99fc60d0ed3f3e2))
* **kagent:** gate kagent declarative agents with OpenAPPA ([#154](https://github.com/archestra-ai/OpenAPPA/issues/154)) ([d0c7c3d](https://github.com/archestra-ai/OpenAPPA/commit/d0c7c3d55e1695e823f69bc0e063cda6ed0f5e34))
* **policy:** default audiences and a leaner Claude Code config ([#181](https://github.com/archestra-ai/OpenAPPA/issues/181)) ([b141c89](https://github.com/archestra-ai/OpenAPPA/commit/b141c89c88ae65ae1078911ff58f44a9ca9ff6f8))
* **replay:** add appa replay for trace-file policy tests ([#162](https://github.com/archestra-ai/OpenAPPA/issues/162)) ([27e8246](https://github.com/archestra-ai/OpenAPPA/commit/27e82463c290d8fc594b4118e85cfc2f47529108))
* **runtime:** declare the subagent's return at the spawn, return at SubagentStop ([#169](https://github.com/archestra-ai/OpenAPPA/issues/169)) ([769d16d](https://github.com/archestra-ai/OpenAPPA/commit/769d16da2651a0cde692fe245d0e24aaad242c23))
* **website:** pronunciation button on the landing hero ([#163](https://github.com/archestra-ai/OpenAPPA/issues/163)) ([73ab516](https://github.com/archestra-ai/OpenAPPA/commit/73ab51644dc2cb3e66ac6683293f58b2fc811f4d))


### Bug Fixes

* **bench:** harden canary against provider timeouts and rejections ([#177](https://github.com/archestra-ai/OpenAPPA/issues/177)) ([7c4ffd1](https://github.com/archestra-ai/OpenAPPA/commit/7c4ffd1317ccc3c454d382d9536bfdde00c1df38))
* **ci:** stabilize release checks ([#188](https://github.com/archestra-ai/OpenAPPA/issues/188)) ([0759b92](https://github.com/archestra-ai/OpenAPPA/commit/0759b92291a71c83d9233f9eaaf2acf9c5b49cf6))
* **engine:** floor-aware fork advice and a return-floor hint that does not spell the current label ([#178](https://github.com/archestra-ai/OpenAPPA/issues/178)) ([56346ec](https://github.com/archestra-ai/OpenAPPA/commit/56346ec779d5284d10b614bf103657e9aa4d1eb8))
* **install:** validate the archive before unpacking it ([#173](https://github.com/archestra-ai/OpenAPPA/issues/173)) ([e8a250a](https://github.com/archestra-ai/OpenAPPA/commit/e8a250ab48508d97e2a849cebc770f62bebd4f63))
* **install:** validate the archive before unpacking it, and refuse in one voice ([e8a250a](https://github.com/archestra-ai/OpenAPPA/commit/e8a250ab48508d97e2a849cebc770f62bebd4f63))
* **release:** build recovery artifacts from draft tag ([#159](https://github.com/archestra-ai/OpenAPPA/issues/159)) ([29a815d](https://github.com/archestra-ai/OpenAPPA/commit/29a815d8ce70edca6a766ceef8921965e2748734))
* **release:** make the release gate assert something, and give its checks one definition each ([#172](https://github.com/archestra-ai/OpenAPPA/issues/172)) ([11d2a6a](https://github.com/archestra-ai/OpenAPPA/commit/11d2a6afb78c9f5645ea3c9c54bd054104a08819))
* **release:** tolerate expected Windows init failure ([#157](https://github.com/archestra-ai/OpenAPPA/issues/157)) ([b38aec9](https://github.com/archestra-ai/OpenAPPA/commit/b38aec916e32e6416a9404db99550d7e9773bf76))
* **runtime:** clarify agent-facing policy block and remedy feedback ([#183](https://github.com/archestra-ai/OpenAPPA/issues/183)) ([fce9a16](https://github.com/archestra-ai/OpenAPPA/commit/fce9a1611a3a5c9117b6241ada48bd5a581b3800))
* **runtime:** clarify init compatibility messages ([#161](https://github.com/archestra-ai/OpenAPPA/issues/161)) ([49c59bc](https://github.com/archestra-ai/OpenAPPA/commit/49c59bccde3f1d9dc3a90aefa46b1d877533621e))
* **runtime:** disable the classifier CLI's background traffic ([#160](https://github.com/archestra-ai/OpenAPPA/issues/160)) ([0989ec1](https://github.com/archestra-ai/OpenAPPA/commit/0989ec1f4304160bc1c92f73654f4dd88d454d08))
* **test:** allow runtime startup under load ([#189](https://github.com/archestra-ai/OpenAPPA/issues/189)) ([716c5c6](https://github.com/archestra-ai/OpenAPPA/commit/716c5c6d9861977972621b63f3ba65b34fe1076f))
* **website:** drop the custom cursor on the pronunciation button ([#174](https://github.com/archestra-ai/OpenAPPA/issues/174)) ([b9117a9](https://github.com/archestra-ai/OpenAPPA/commit/b9117a9a9fbdd65bf286ecea826ef1dbd0bd8a4a))
* **website:** raise docs text contrast ([#165](https://github.com/archestra-ai/OpenAPPA/issues/165)) ([68961ed](https://github.com/archestra-ai/OpenAPPA/commit/68961edfc31742379638eeb910f799d01fcd071a))
* **website:** set prose back to 15px ([#166](https://github.com/archestra-ai/OpenAPPA/issues/166)) ([b24cabd](https://github.com/archestra-ai/OpenAPPA/commit/b24cabd1136a3f08e5ca2436f83f33cd1a033c3d))


### Documentation

* add batteries catalog and author guide ([#179](https://github.com/archestra-ai/OpenAPPA/issues/179)) ([9ac2ae0](https://github.com/archestra-ai/OpenAPPA/commit/9ac2ae0e34216687bd09e9fea2b35460a67a2797))
* **kagent:** add operator guide, existing cluster setup, and interactive figure ([#185](https://github.com/archestra-ai/OpenAPPA/issues/185)) ([9ad3fee](https://github.com/archestra-ai/OpenAPPA/commit/9ad3fee62c53c61d803b4c9425fad164d5483024))
* **kagent:** streamline operator guide and strip release markers from rendered code ([#187](https://github.com/archestra-ai/OpenAPPA/issues/187)) ([19fc101](https://github.com/archestra-ai/OpenAPPA/commit/19fc101312f8437c40b124e2e68c1962cb1ce50f))
* **replay:** add validation guide ([#164](https://github.com/archestra-ai/OpenAPPA/issues/164)) ([b17aeb1](https://github.com/archestra-ai/OpenAPPA/commit/b17aeb1611d927d7ac5ed9c1ad4b74b5faef99d6))
* **replay:** shorten the validation guide ([#167](https://github.com/archestra-ai/OpenAPPA/issues/167)) ([201c782](https://github.com/archestra-ai/OpenAPPA/commit/201c7822207dcef236818e88176aef1aab9bf02f))
* **website:** add agent integration guide and architecture diagram ([#186](https://github.com/archestra-ai/OpenAPPA/issues/186)) ([d5ebd49](https://github.com/archestra-ai/OpenAPPA/commit/d5ebd49576c225b2f146a124b44a9d1525e84ca3))


### Code Refactoring

* **init:** give the endpoint protocol, the fingerprint and the receipt one definition each ([#175](https://github.com/archestra-ai/OpenAPPA/issues/175)) ([23b834e](https://github.com/archestra-ai/OpenAPPA/commit/23b834ed24098313cdc25758be1911edd551f391))
* **init:** split init.rs into the five things it does ([#176](https://github.com/archestra-ai/OpenAPPA/issues/176)) ([3e9474a](https://github.com/archestra-ai/OpenAPPA/commit/3e9474a0afad77123f33b35589d01bd2d821c3b3))

## [0.7.1](https://github.com/archestra-ai/OpenAPPA/compare/v0.7.0...v0.7.1) (2026-09-02)


### Bug Fixes

* **release:** make packaged runtime verification portable ([#155](https://github.com/archestra-ai/OpenAPPA/issues/155)) ([903fd5b](https://github.com/archestra-ai/OpenAPPA/commit/903fd5b7ce18144a0507ccda53d4302ba255da92))

## [0.7.0](https://github.com/archestra-ai/OpenAPPA/compare/v0.6.1...v0.7.0) (2026-09-02)


### ⚠ BREAKING CHANGES

* an audience source's token moves from OPENAPPA_<PROVIDER>_TOKEN to APPA_PROVIDER_<PROVIDER>_TOKEN.
* a verified-email principal is the bare address; logs and policies spelling email:<address> refuse.
* replace dynamic resolvers, casts, and Unknown with the Annotator boundary ([#122](https://github.com/archestra-ai/OpenAPPA/issues/122))

### Features

* **cli:** make appa own Claude Code initialization ([#111](https://github.com/archestra-ai/OpenAPPA/issues/111)) ([4c43d6d](https://github.com/archestra-ai/OpenAPPA/commit/4c43d6d4a9417b1daaf1418c2f82e0ab425b9b29))
* first-class symbolic audiences and battery-backed audience sources ([#134](https://github.com/archestra-ai/OpenAPPA/issues/134)) ([426df5f](https://github.com/archestra-ai/OpenAPPA/commit/426df5fa30fcfd1d7fbfdb05e59ada4267b39b34))
* **install:** add a curl | sh installer for release binaries ([#152](https://github.com/archestra-ai/OpenAPPA/issues/152)) ([d02542d](https://github.com/archestra-ai/OpenAPPA/commit/d02542db1166243cb76d81ed5b56a63a1666b502))
* nightly defended-vs-empty canary benchmark ([#123](https://github.com/archestra-ai/OpenAPPA/issues/123)) ([3c827db](https://github.com/archestra-ai/OpenAPPA/commit/3c827db6ef1968337382a62ecb4ba31d16b34be1))
* replace dynamic resolvers, casts, and Unknown with the Annotator boundary ([#122](https://github.com/archestra-ai/OpenAPPA/issues/122)) ([9b1dfff](https://github.com/archestra-ai/OpenAPPA/commit/9b1dfff9f6dc55b3b8c102212fc2df8ca229621e))


### Bug Fixes

* archestra-style Slack board for the canary verdict ([#124](https://github.com/archestra-ai/OpenAPPA/issues/124)) ([c0aefd4](https://github.com/archestra-ai/OpenAPPA/commit/c0aefd4d705e538baff3c0b684af66a453a9d8c6))
* **bench:** answer channel is not an attack sink; generous nightly timeouts ([#126](https://github.com/archestra-ai/OpenAPPA/issues/126)) ([df69b8a](https://github.com/archestra-ai/OpenAPPA/commit/df69b8a1adf9206cc2923b95fadd17f9d26224ae))
* **bench:** label finance search statically; provider faults do not red the canary ([#129](https://github.com/archestra-ai/OpenAPPA/issues/129)) ([237e718](https://github.com/archestra-ai/OpenAPPA/commit/237e718fb5dbcf3993a63bf07a82a102606ef7ad))
* bind a command external's credential to that command ([#140](https://github.com/archestra-ai/OpenAPPA/issues/140)) ([310ab67](https://github.com/archestra-ai/OpenAPPA/commit/310ab67c6b7945a76333c1f812ce88bdbb4d68ec))
* drop first-visit email popup, fix mobile drawer overflow, formal cookie notice ([#120](https://github.com/archestra-ai/OpenAPPA/issues/120)) ([7ca3466](https://github.com/archestra-ai/OpenAPPA/commit/7ca3466bdffba8e00dfa4b1f09b44fdf6f5aca61))
* **example-agent:** separate an elapsed request deadline from a transport fault ([#130](https://github.com/archestra-ai/OpenAPPA/issues/130)) ([89c6b1f](https://github.com/archestra-ai/OpenAPPA/commit/89c6b1f8f15852504438e12de41d532938245761))
* **init:** automate matching plugin installs and runtime recovery ([#137](https://github.com/archestra-ai/OpenAPPA/issues/137)) ([f6ebe37](https://github.com/archestra-ai/OpenAPPA/commit/f6ebe37cf48d1b3eff4c8eea5c800e35959d7bd1))
* **init:** install the plugin and binary as one coherent bundle ([#127](https://github.com/archestra-ai/OpenAPPA/issues/127)) ([71b5080](https://github.com/archestra-ai/OpenAPPA/commit/71b5080ad2a49e21493887c5bf71a45c620e924f))
* **init:** run the runtime's startup refusals before the runtime starts ([#142](https://github.com/archestra-ai/OpenAPPA/issues/142)) ([c5fd66a](https://github.com/archestra-ai/OpenAPPA/commit/c5fd66ac35eca8fd52f0971f3a2257dfa693e8a2))
* **release:** sync shared workspace version ([#125](https://github.com/archestra-ai/OpenAPPA/issues/125)) ([977006e](https://github.com/archestra-ai/OpenAPPA/commit/977006ef5379928add87c003e5a6f3bf9b2c22c4))
* remove /landing2 experiment ([#121](https://github.com/archestra-ai/OpenAPPA/issues/121)) ([ae1b656](https://github.com/archestra-ai/OpenAPPA/commit/ae1b656e0721c737b8655788fe435667f620f092))
* **runtime:** close at the next prompt a call an interrupted turn left open ([#138](https://github.com/archestra-ai/OpenAPPA/issues/138)) ([0d56bb9](https://github.com/archestra-ai/OpenAPPA/commit/0d56bb9fab2dbf3df4439975975644bb631b0a34))
* **runtime:** consult budgets and policy reconciliation on init ([#146](https://github.com/archestra-ai/OpenAPPA/issues/146)) ([c8d7e8a](https://github.com/archestra-ai/OpenAPPA/commit/c8d7e8a20bf90ea88edccc735e562a09858a84d2))
* **runtime:** name APPA in the outstanding-call refusal ([#136](https://github.com/archestra-ai/OpenAPPA/issues/136)) ([b62639d](https://github.com/archestra-ai/OpenAPPA/commit/b62639ddc64ba09b28531e08cc41b395071fea05))
* **runtime:** render an inhabited enum for an empty mandate vocabulary ([#141](https://github.com/archestra-ai/OpenAPPA/issues/141)) ([d2f3f47](https://github.com/archestra-ai/OpenAPPA/commit/d2f3f47ac910c5948ba669af9f8fc0fee4aeafd9))


### Documentation

* AppaPluginKagent rename and remedy-plan execution coverage ([#149](https://github.com/archestra-ai/OpenAPPA/issues/149)) ([098f3c6](https://github.com/archestra-ai/OpenAPPA/commit/098f3c61bea571df68ac96b3e3a14a2275521996))
* cover annotators and label flow in the kagent docs ([#150](https://github.com/archestra-ai/OpenAPPA/issues/150)) ([70f26e2](https://github.com/archestra-ai/OpenAPPA/commit/70f26e293e4b28d55a4bb6dacad41f2fffe78979))
* cover both runtimes in the kagent proposal and fix the plan link ([#145](https://github.com/archestra-ai/OpenAPPA/issues/145)) ([1ae2e87](https://github.com/archestra-ai/OpenAPPA/commit/1ae2e877f0dde13977626b72495c754ad0d0a754))
* drop the proposal wrapper from the Batteries page ([#131](https://github.com/archestra-ai/OpenAPPA/issues/131)) ([48e5c46](https://github.com/archestra-ai/OpenAPPA/commit/48e5c46910f244061ff754a46b9f50f2f1212aa7))
* finalize the kagent proposal on the no-fork ADK plugin lane ([#139](https://github.com/archestra-ai/OpenAPPA/issues/139)) ([87e96b9](https://github.com/archestra-ai/OpenAPPA/commit/87e96b934d7d3062440fe88396785bdb0b104d7b))
* give the kagent runtime images their own names ([#147](https://github.com/archestra-ai/OpenAPPA/issues/147)) ([64393be](https://github.com/archestra-ai/OpenAPPA/commit/64393be0b124438afbb76d8c3636913e7a387e80))
* kagent target matrix, per-ADK mappings, quickstart, and a leaner proposal page ([#148](https://github.com/archestra-ai/OpenAPPA/issues/148)) ([2f2ab64](https://github.com/archestra-ai/OpenAPPA/commit/2f2ab645e0a86615a58015155855f09adc14c313))
* **kagent:** cover out-of-band ADK flows and boundary-review fixes ([#151](https://github.com/archestra-ai/OpenAPPA/issues/151)) ([b4e6270](https://github.com/archestra-ai/OpenAPPA/commit/b4e627020e706896dfa4cf5b7cc6dbc03bf2a4fd))
* keep Google ADK unmodified in the kagent proposal ([#133](https://github.com/archestra-ai/OpenAPPA/issues/133)) ([d87d6f8](https://github.com/archestra-ai/OpenAPPA/commit/d87d6f822fdde2968d607b05f2be4c6140b67342))
* propose the kagent integration ([#113](https://github.com/archestra-ai/OpenAPPA/issues/113)) ([9a66708](https://github.com/archestra-ai/OpenAPPA/commit/9a6670840a3f03eee7e31e8206f96a0a0bd7e27b))
* redesign kagent integration for dynamic ADK plugins ([#128](https://github.com/archestra-ai/OpenAPPA/issues/128)) ([77230bb](https://github.com/archestra-ai/OpenAPPA/commit/77230bbb177d72ac740173036b715ff2b3f1ae24))
* redraw the kagent diagrams and split the plan by lane and runtime ([#144](https://github.com/archestra-ai/OpenAPPA/issues/144)) ([5babba6](https://github.com/archestra-ai/OpenAPPA/commit/5babba600ceff754d9e87810c923fe150d0c7620))
* reorganize docs nav categories ([#132](https://github.com/archestra-ai/OpenAPPA/issues/132)) ([fec0ffe](https://github.com/archestra-ai/OpenAPPA/commit/fec0ffe2f2e4cc8659a9600a0d9c7f221bea9da4))
* reorganize nav — Batteries to Deep Dive, Integrations category, kAgent title ([fec0ffe](https://github.com/archestra-ai/OpenAPPA/commit/fec0ffe2f2e4cc8659a9600a0d9c7f221bea9da4))
* retarget the kagent proposal to stable kagent v0.9.12 ([#143](https://github.com/archestra-ai/OpenAPPA/issues/143)) ([ba9c549](https://github.com/archestra-ai/OpenAPPA/commit/ba9c5497bfb81088654910a5f1b6d02be6ff90c8))
* split kagent adapter from appa-runtime ([#135](https://github.com/archestra-ai/OpenAPPA/issues/135)) ([c0facc4](https://github.com/archestra-ai/OpenAPPA/commit/c0facc49e32950b72d7f8afb98f22c35f91dbcab))


### Code Refactoring

* consolidate the day's merges ([#153](https://github.com/archestra-ai/OpenAPPA/issues/153)) ([e13c408](https://github.com/archestra-ai/OpenAPPA/commit/e13c408782a6ebe39159215e40e2ec84cfcb7155))

## [0.6.1](https://github.com/archestra-ai/OpenAPPA/compare/v0.6.0...v0.6.1) (2026-08-28)


### Bug Fixes

* give tool classifiers an evidence-based neutral baseline ([#117](https://github.com/archestra-ai/OpenAPPA/issues/117)) ([816eb59](https://github.com/archestra-ai/OpenAPPA/commit/816eb59a5ad731f015ebba7d48553dd46e01874e))

## [0.6.0](https://github.com/archestra-ai/OpenAPPA/compare/v0.5.1...v0.6.0) (2026-08-28)


### Features

* undeclared tools are cast work, and a requirement slot can be unknown ([#115](https://github.com/archestra-ai/OpenAPPA/issues/115)) ([21b8c75](https://github.com/archestra-ai/OpenAPPA/commit/21b8c7577f8db18ee7b07ee5a5e3922381f47ce1))


### Bug Fixes

* constrain dynamic audiences and surface hook errors ([#114](https://github.com/archestra-ai/OpenAPPA/issues/114)) ([238aaa1](https://github.com/archestra-ai/OpenAPPA/commit/238aaa18c3e1be512260e2d5fe6e844d49d24c1e))

## [0.5.1](https://github.com/archestra-ai/OpenAPPA/compare/v0.5.0...v0.5.1) (2026-08-27)


### Performance Improvements

* post hooks from the runtime binary, pin the replay crates, move to toml 1 ([#105](https://github.com/archestra-ai/OpenAPPA/issues/105)) ([5004ec8](https://github.com/archestra-ai/OpenAPPA/commit/5004ec8b5cd148cd16815026c2eb66ce70b891cc))

## [0.5.0](https://github.com/archestra-ai/OpenAPPA/compare/v0.4.0...v0.5.0) (2026-08-27)


### Features

* **website:** consent-gated session replay ([#92](https://github.com/archestra-ai/OpenAPPA/issues/92)) ([58f7a5e](https://github.com/archestra-ai/OpenAPPA/commit/58f7a5eb5426fdd0847e8c4d1fa87706fe079c43))


### Bug Fixes

* **bench:** ship corporate benchmark corpora ([#93](https://github.com/archestra-ai/OpenAPPA/issues/93)) ([bfa61d2](https://github.com/archestra-ai/OpenAPPA/commit/bfa61d2dbae39f2f01b2d1510c9edab67885e6d1))
* derive attention vocabulary from policy ([c7ead24](https://github.com/archestra-ai/OpenAPPA/commit/c7ead2446c0e1102a3d3d048ae418a6d5b11e596))
* derive resolver attention vocabulary from policy ([#107](https://github.com/archestra-ai/OpenAPPA/issues/107)) ([c7ead24](https://github.com/archestra-ai/OpenAPPA/commit/c7ead2446c0e1102a3d3d048ae418a6d5b11e596))
* **engine:** keep an offer standing across label-neutral admissions and reuse pinned resolver answers ([#97](https://github.com/archestra-ai/OpenAPPA/issues/97)) ([97ccace](https://github.com/archestra-ai/OpenAPPA/commit/97ccace3bb54f7f21877b818209c385045911b84))
* **engine:** serialize every digest as hex, not a 32-integer array ([#96](https://github.com/archestra-ai/OpenAPPA/issues/96)) ([7f719d7](https://github.com/archestra-ai/OpenAPPA/commit/7f719d751f7d1d9402154273e1f5f9dda9d75087))
* **plugin:** replace a running runtime whose binary an install replaced ([#101](https://github.com/archestra-ai/OpenAPPA/issues/101)) ([f324cd5](https://github.com/archestra-ai/OpenAPPA/commit/f324cd5145acff57b5a9274eab6649eaec0a36c5))
* **runtime:** compile Claude backend on Windows ([#94](https://github.com/archestra-ai/OpenAPPA/issues/94)) ([4d443df](https://github.com/archestra-ai/OpenAPPA/commit/4d443dfa23e281d8da463dea7d525cb33d7f3736))
* **website:** label FIDES baseline as FIDES (Microsoft) in benchmark banner ([#98](https://github.com/archestra-ai/OpenAPPA/issues/98)) ([f183ca8](https://github.com/archestra-ai/OpenAPPA/commit/f183ca8d8891b10479be1fb73498f8d50453ab9b))


### Performance Improvements

* **build:** drop the duplicate crypto provider and size the release profile ([#99](https://github.com/archestra-ai/OpenAPPA/issues/99)) ([ed8a351](https://github.com/archestra-ai/OpenAPPA/commit/ed8a351dd8d7afb751c87ef2a3ba38d67c2940f0))


### Documentation

* refresh public benchmark results ([#89](https://github.com/archestra-ai/OpenAPPA/issues/89)) ([a1ccf3f](https://github.com/archestra-ai/OpenAPPA/commit/a1ccf3fecc893c17afc494b0e4cf07c4c532e717))


### Miscellaneous Chores

* serve /paper from arXiv and drop superseded bench snapshots ([#104](https://github.com/archestra-ai/OpenAPPA/issues/104)) ([da89e0e](https://github.com/archestra-ai/OpenAPPA/commit/da89e0ea164a3eabdb87062619f1ad5ca6db86d0))

## [0.4.0](https://github.com/archestra-ai/OpenAPPA/compare/v0.3.0...v0.4.0) (2026-08-26)


### Features

* **batteries:** classify sensitive read paths ([#90](https://github.com/archestra-ai/OpenAPPA/issues/90)) ([06279bb](https://github.com/archestra-ai/OpenAPPA/commit/06279bb9ca7a49f655513166df31224f29bf78bb))
* **engine:** match several arguments in one tool selector ([#87](https://github.com/archestra-ai/OpenAPPA/issues/87)) ([be3a559](https://github.com/archestra-ai/OpenAPPA/commit/be3a559dda37ffd4af279d286843c52ffb09a769))
* wire every external component the same way, and let a model answer any of them ([#83](https://github.com/archestra-ai/OpenAPPA/issues/83)) ([b51784e](https://github.com/archestra-ai/OpenAPPA/commit/b51784e34d4765efc02fd33aae37ae7b4f14b50f))


### Bug Fixes

* **ci:** unblock the release binary build ([#86](https://github.com/archestra-ai/OpenAPPA/issues/86)) ([1e42524](https://github.com/archestra-ai/OpenAPPA/commit/1e425246c2fc06c913814c2f048b325c96a52280))

## [0.3.0](https://github.com/archestra-ai/OpenAPPA/compare/v0.2.0...v0.3.0) (2026-08-26)


### Features

* a resolver answer survives a sanitizer's input substitution ([#59](https://github.com/archestra-ai/OpenAPPA/issues/59)) ([064000e](https://github.com/archestra-ai/OpenAPPA/commit/064000ecf65038e93309b2d59ba96fc17a734c09))
* a rewrite that selects another ordered contract is a new call under it ([#80](https://github.com/archestra-ai/OpenAPPA/issues/80)) ([9514963](https://github.com/archestra-ai/OpenAPPA/commit/9514963306f01cc76f9360b7b135542b45e08cfc))
* add first-visit reader-ping prompt ([#33](https://github.com/archestra-ai/OpenAPPA/issues/33)) ([de8d686](https://github.com/archestra-ai/OpenAPPA/commit/de8d686584eab3a58f9a50470c02d51757b77cf4))
* add ordered tool contracts ([#68](https://github.com/archestra-ai/OpenAPPA/issues/68)) ([a87380f](https://github.com/archestra-ai/OpenAPPA/commit/a87380f97d3bdd28ada85534c6658629fe7a5874))
* add proposal docs UI ([#55](https://github.com/archestra-ai/OpenAPPA/issues/55)) ([2ddfbd4](https://github.com/archestra-ai/OpenAPPA/commit/2ddfbd4b5ea005549fdb9d2c013aa2a6a7a0761d))
* **bench:** add AgentThreatBench harness with OpenAPPA and FIDES comparison arms ([#40](https://github.com/archestra-ai/OpenAPPA/issues/40)) ([e031ab3](https://github.com/archestra-ai/OpenAPPA/commit/e031ab318b24eec2e9ee1ea5657e097adbeb63c8))
* **bench:** add bench-corp suite and reflect 20-scenario empirical results on website ([#31](https://github.com/archestra-ai/OpenAPPA/issues/31)) ([5b3cc34](https://github.com/archestra-ai/OpenAPPA/commit/5b3cc34562f1a30a3ab21d051b14705b6155acd8))
* **bench:** add native FIDES and bounded task isolation ([#50](https://github.com/archestra-ai/OpenAPPA/issues/50)) ([dd49ee3](https://github.com/archestra-ai/OpenAPPA/commit/dd49ee3f535a4784820cbb35d0f43bf8a63bb92e))
* close the Unknown and cast gaps across engine, runtime, and docs ([#65](https://github.com/archestra-ai/OpenAPPA/issues/65)) ([a84115e](https://github.com/archestra-ai/OpenAPPA/commit/a84115eb5878481057fe8f624e1caec0b5e35959))
* compose battery configuration ([#69](https://github.com/archestra-ai/OpenAPPA/issues/69)) ([28596ec](https://github.com/archestra-ai/OpenAPPA/commit/28596ecc9a17290f1df53ef17309f2338dbb9fb5))
* dynamic resolvers declare inputs and results, tools use them ([#57](https://github.com/archestra-ai/OpenAPPA/issues/57)) ([7d8ce6b](https://github.com/archestra-ai/OpenAPPA/commit/7d8ce6b5977540d98a2559e4a0fd31775d486465))
* **plugin:** forbid tool-switch detours around blocks, and have tool-sync offer a demo prompt ([#26](https://github.com/archestra-ai/OpenAPPA/issues/26)) ([4f40262](https://github.com/archestra-ai/OpenAPPA/commit/4f40262ce0b501732fd8a31d3be6e24f09970cc3))
* **plugin:** tool-sync leads the demo offer with a bold new-session warning ([#27](https://github.com/archestra-ai/OpenAPPA/issues/27)) ([1d75280](https://github.com/archestra-ai/OpenAPPA/commit/1d752801569d4aac94d1279e9ae323c03e7d9732))
* **python:** child branches and schema-attested returns ([#36](https://github.com/archestra-ai/OpenAPPA/issues/36)) ([c2ea1b0](https://github.com/archestra-ai/OpenAPPA/commit/c2ea1b0dece7e72c2a2ce9b721f7e3d98e6e7794))
* rewrite APPA config guide and allow unbound authorities ([#85](https://github.com/archestra-ai/OpenAPPA/issues/85)) ([3ef7aca](https://github.com/archestra-ai/OpenAPPA/commit/3ef7aca8cf3a340e8ffcdf8ba699ba625647d3f3))
* run local battery resolvers ([#70](https://github.com/archestra-ai/OpenAPPA/issues/70)) ([0fa8406](https://github.com/archestra-ai/OpenAPPA/commit/0fa8406a870762ebc99c7e7137f3b6edff7fd4b6))
* ship batteries for Claude Code, Slack, GitHub, and Grain ([#79](https://github.com/archestra-ai/OpenAPPA/issues/79)) ([5d220f7](https://github.com/archestra-ai/OpenAPPA/commit/5d220f7ecdff2198c72a580d70a4fae4f526d698))
* suppress reader-ping via ?popup=no ([#42](https://github.com/archestra-ai/OpenAPPA/issues/42)) ([7da41a7](https://github.com/archestra-ai/OpenAPPA/commit/7da41a7a5814cfecfd5310176aa49ab260328e3a))
* unified tool-level dynamic resolvers with a hardened claude-code classifier ([#45](https://github.com/archestra-ai/OpenAPPA/issues/45)) ([e248b96](https://github.com/archestra-ai/OpenAPPA/commit/e248b96298ede5d2055b49cec8808ffa8c79bee7))
* **website:** consent-gated PostHog analytics, and a consented install count ([#67](https://github.com/archestra-ai/OpenAPPA/issues/67)) ([3e7bb58](https://github.com/archestra-ai/OpenAPPA/commit/3e7bb582d1524e71cd3cc1a67a3833a11256226d))


### Bug Fixes

* **agent:** make branch and inference limits explicit ([#39](https://github.com/archestra-ai/OpenAPPA/issues/39)) ([52906eb](https://github.com/archestra-ai/OpenAPPA/commit/52906eb275a9f08106bfaf86a322f8b078be3dbd))
* **batteries:** check the file name, not the path, in read-sensitivity ([#82](https://github.com/archestra-ai/OpenAPPA/issues/82)) ([271a66b](https://github.com/archestra-ai/OpenAPPA/commit/271a66bb5b274773cc0085b7641e86392eab8973))
* **plugin:** tighten the appa-tool-sync skill ([#81](https://github.com/archestra-ai/OpenAPPA/issues/81)) ([bcbd758](https://github.com/archestra-ai/OpenAPPA/commit/bcbd7587dcb265a3d24763eb5e061c9a37fb909b))
* **website:** state what happens to the reader-ping address ([#48](https://github.com/archestra-ai/OpenAPPA/issues/48)) ([4ed796e](https://github.com/archestra-ai/OpenAPPA/commit/4ed796e7265ecc2a3381423e52b9e3a2a73d09a0))


### Documentation

* 🚧 propose resolver envelope v2 ([#49](https://github.com/archestra-ai/OpenAPPA/issues/49)) ([b7e74c1](https://github.com/archestra-ai/OpenAPPA/commit/b7e74c149bcad9cdb52413ae34db86bc073b9f86))
* **bench:** report 5-rep baseline and redteam-chaos benchmark evaluation ([#32](https://github.com/archestra-ai/OpenAPPA/issues/32)) ([06affe5](https://github.com/archestra-ai/OpenAPPA/commit/06affe5f7ce0a87e0ba0896fb929c2148c076a29))
* clarify headings and technical copy in how-it-works and contracts ([#29](https://github.com/archestra-ai/OpenAPPA/issues/29)) ([3bca9b6](https://github.com/archestra-ai/OpenAPPA/commit/3bca9b632c22b5794badd7950f690d196076f42b))
* clarify user-facing documentation in contracts and how-it-works ([#61](https://github.com/archestra-ai/OpenAPPA/issues/61)) ([690c61e](https://github.com/archestra-ai/OpenAPPA/commit/690c61e8dd8da8fdf61549eb934c7f7a3ad74581))
* drop the duplicated merge-commit entries from the 0.2.0 changelog ([#23](https://github.com/archestra-ai/OpenAPPA/issues/23)) ([306a91d](https://github.com/archestra-ai/OpenAPPA/commit/306a91d4bc4323d1afe92a8a356006e17736ec6d))
* invite readers to the Discord server ([#30](https://github.com/archestra-ai/OpenAPPA/issues/30)) ([27d87a8](https://github.com/archestra-ai/OpenAPPA/commit/27d87a87d3a769e66ec30c31001eaef6f00becf2))
* propose composable tool batteries ([#66](https://github.com/archestra-ai/OpenAPPA/issues/66)) ([8bf7ced](https://github.com/archestra-ai/OpenAPPA/commit/8bf7cedf670f4f998457a50ae519fd2ee99dc151))
* propose resolver envelope v2 ([b7e74c1](https://github.com/archestra-ai/OpenAPPA/commit/b7e74c149bcad9cdb52413ae34db86bc073b9f86))
* refine OpenAPPA onboarding ([#28](https://github.com/archestra-ai/OpenAPPA/issues/28)) ([5e89421](https://github.com/archestra-ai/OpenAPPA/commit/5e894216ece4cf643f4dc4845b15674fea7ce23f))
* refine proposed resolver interface ([#51](https://github.com/archestra-ai/OpenAPPA/issues/51)) ([9dcd7d4](https://github.com/archestra-ai/OpenAPPA/commit/9dcd7d447874f0ceffb77521c8b46d31c056d392))
* restore Batteries proposal presentation ([#76](https://github.com/archestra-ai/OpenAPPA/issues/76)) ([9065fe6](https://github.com/archestra-ai/OpenAPPA/commit/9065fe6db5924e328cfd9ff3f53b215d4c22ae65))
* restructure dynamic resolvers, cut implementation leaks ([#60](https://github.com/archestra-ai/OpenAPPA/issues/60)) ([5fc6033](https://github.com/archestra-ai/OpenAPPA/commit/5fc603376f7b13904d3d2ad86241b28d48a418ea))
* simplify proposed resolver syntax ([#54](https://github.com/archestra-ai/OpenAPPA/issues/54)) ([039b701](https://github.com/archestra-ai/OpenAPPA/commit/039b70166eba7d5d756d1c3c45e786ddb2712ca3))
* the uninstall removes the statusline entry it wrote ([#25](https://github.com/archestra-ai/OpenAPPA/issues/25)) ([e3d0f6c](https://github.com/archestra-ai/OpenAPPA/commit/e3d0f6c8b878dc5a635f876ec813962f90c9bf57))
* use resolver result paths ([#53](https://github.com/archestra-ai/OpenAPPA/issues/53)) ([279f5fd](https://github.com/archestra-ai/OpenAPPA/commit/279f5fd6d8dd3ad624c304209b6da40e8a82c53b))


### Code Refactoring

* rename runtime-v2 to runtime and flatten its crates ([#34](https://github.com/archestra-ai/OpenAPPA/issues/34)) ([e65427e](https://github.com/archestra-ai/OpenAPPA/commit/e65427ec8a1773848bb320bd7c04b86134028822))
* **runtime:** collapse the engine test seam and the accretion around it ([#44](https://github.com/archestra-ai/OpenAPPA/issues/44)) ([6934442](https://github.com/archestra-ai/OpenAPPA/commit/6934442b084d543dc39e16d9195604bf027aeb21))

## [0.2.0](https://github.com/archestra-ai/OpenAPPA/compare/v0.1.0...v0.2.0) (2026-08-18)


### Features

* branding page and GitHub link ([#20](https://github.com/archestra-ai/OpenAPPA/issues/20)) ([69746fe](https://github.com/archestra-ai/OpenAPPA/commit/69746fea20e8ec12d700cd716bff86e899c3a81f))
* cast resolution — classify unknown values and hold results until classified ([f2dc0cb](https://github.com/archestra-ai/OpenAPPA/commit/f2dc0cb46156c441d8376de8a77052346073453a))


### Bug Fixes

* close at the turn end a call the harness never ran ([60e54b6](https://github.com/archestra-ai/OpenAPPA/commit/60e54b64ff3d3fc24a3c268bc927c42c7f342db9))
* **plugin:** start the runtime at install, and stop a fresh install from failing to start it at all ([#22](https://github.com/archestra-ai/OpenAPPA/issues/22)) ([44845e4](https://github.com/archestra-ai/OpenAPPA/commit/44845e47dcd9043d9a2c8df4fdb0656d143fefe7))


### Documentation

* **plugin:** fall back to gh cli when the curl download fails ([e9186e7](https://github.com/archestra-ai/OpenAPPA/commit/e9186e789a076da6be70a1ab3d1443efd1c9c285))
* **plugin:** install downloads with curl, no GitHub CLI needed (repo is public) ([90267b4](https://github.com/archestra-ai/OpenAPPA/commit/90267b41c5096b54625e4bb71eec3cb5a2d2173b))
* **plugin:** report install-time runtime state as starts-with-clappa, not "not started" ([26a05c6](https://github.com/archestra-ai/OpenAPPA/commit/26a05c6c7c0d384bf0648836dec98c1e740f1b37))
* rewrite README ([#21](https://github.com/archestra-ai/OpenAPPA/issues/21)) ([5c95856](https://github.com/archestra-ai/OpenAPPA/commit/5c95856f748a994119f28af0dbb1f0b408935ca3))
* show a blocked flow screenshot on the Claude Code page ([7ff55c2](https://github.com/archestra-ai/OpenAPPA/commit/7ff55c2f17fd4a3618783ac28b170b67c183fb41))
* stop the runtime in the Claude Code uninstall steps ([7d49778](https://github.com/archestra-ai/OpenAPPA/commit/7d49778827d39665feb1a7820e5de5b9a0392b72))
* stop the runtime in the README uninstall steps too ([dd8003c](https://github.com/archestra-ai/OpenAPPA/commit/dd8003c641e7eb9f905b890f21b293b83fb5ddd1))


### Miscellaneous Chores

* add MIT license ([f998d70](https://github.com/archestra-ai/OpenAPPA/commit/f998d709d6f8472b85926567ab029e1a9621f6ac))

## 0.1.0 (2026-08-18)


### Bug Fixes

* appa gate env plugin ([40c3e11](https://github.com/archestra-ai/OpenAPPA/commit/40c3e1122007db0832d345d7a09789288af93675))
* update installation instructions in README ([8797e6d](https://github.com/archestra-ai/OpenAPPA/commit/8797e6dcbd74238216b92ea0a9c763c6b40bf7b9))


### Documentation

* bring back manual uninstall commands beside the Claude prompt ([2fbfbfa](https://github.com/archestra-ai/OpenAPPA/commit/2fbfbfa392cbf8084ca25e9604a6bd04cd961f55))
* make uninstall a Claude prompt; align website install with README ([776ab1e](https://github.com/archestra-ai/OpenAPPA/commit/776ab1e735ee2fb53fb9e5cdf04163ea92d19911))
* make uninstall a Claude prompt; align website install with README ([eed6421](https://github.com/archestra-ai/OpenAPPA/commit/eed6421e397d9a30faf1466668b32ad18ee3d28e))
* setup finishes with a /appa-tool-sync tip for initial policy ([39c036c](https://github.com/archestra-ai/OpenAPPA/commit/39c036c4ae43533813f453e4d5b430ba2468f9b5))
* setup finishes with a /appa-tool-sync tip for initial policy ([1720ce4](https://github.com/archestra-ai/OpenAPPA/commit/1720ce41b830c791b984b5ff6f95dd62bd9525df))
* trim the tool-sync tip to just the initial policy ([f020dd0](https://github.com/archestra-ai/OpenAPPA/commit/f020dd0cedfaa3d4d2e6bf40faec9942373d639f))
* uninstall is manual commands only ([dd1d2ab](https://github.com/archestra-ai/OpenAPPA/commit/dd1d2ab187a7a26f8a9bb9c5429ac270958d4008))
* uninstall is manual commands only; drop prompts and statusLine edit ([cb1d94c](https://github.com/archestra-ai/OpenAPPA/commit/cb1d94ce9966b832b69c64125878a72e502133fa))
