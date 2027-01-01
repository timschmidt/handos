# Faults that got through, and what guards against them

Each of these was once on the real device, on the website, or in a tool that the owner ran. Beside it stands the test that fails if it comes back. What was found before anybody met it, in the simulator or by random input, is not listed: those tests are beside the code, many with names that begin with `regress_`.

`tools/test_regressions.py` looks whether each test named here is still there. Who mends such a fault adds a line, in the same commit as the test.

## The website

| What happened | Cause | Guard |
|---|---|---|
| The page Try stayed at its start for whoever came back, from 24 December 2026 on | reminders of months were due at once, and an alarm during the start led back to a page that leads nowhere. The tests stood in June | `an_alarm_during_the_start_ends_in_home`, `whoever_comes_hours_later_is_in_home_at_once`, `whoever_comes_again_finds_it_running_1`; `page.mjs` of hand-web, with real browsers and other dates |
| Home could not be scrolled with a slow finger or the wheel | movements smaller than a row were dropped, and the page did not know the wheel | `home_follows_a_slow_finger_row_by_row_and_back`, `the_wheel_moves_a_list_both_ways`; `page.mjs` of hand-web |
| A device that hung after the restart was given up by the page Install | the restart into the loader was tried once | `a device that hangs after the restart is restarted again` in `page.mjs` of hand-install |

## Screens

| What happened | Cause | Guard |
|---|---|---|
| A line under the title went grey where a menu had been | a menu slid over it, white over black; the panel gives such a pixel its charge back but not its darkness | `nothing_that_slides_wipes_the_line_under_the_title`, `what_opens_over_a_page_leaves_no_grey_on_the_title` |
| The form for an SSH key stored an entry with a title, and no key | its end was that of every other form | `the_form_for_a_key_makes_one` |
| A contact that was deleted in its editor left an empty page | Back went to its card, which was gone | `a_contact_deleted_in_its_editor_leaves_no_empty_card` |
| No finger could star a contact: a tap anywhere in the command bar opened the categories | the wide target of a choice in a list reached the bar too | `a_choice_in_the_bar_leaves_its_neighbours_alone` |
| Music left its place in Home without a card | the list was counted without it | `apps_keep_their_places_without_a_card_and_say_that_it_is_missing` |
| `b d h k l t` stood a pixel too low in books and headings | the program that drew the letters rounded each one by itself | `letters_of_books_stand_on_the_line` |
| The list of books had rows missing | a list that was drawn while it loaded asked for the next row, and threw the others away | `regress_a_list_that_is_drawn_while_it_loads` |
| A map from a computer was there only after a restart | the catalogue of maps was read once | `files_come_onto_the_card` |
| A picture, a book or a recording copied while the lists were read was missing | the folder was not read again | `a_file_that_comes_while_the_lists_are_read` |

## Promises that were not kept

| What happened | Cause | Guard |
|---|---|---|
| A reminder in the past was accepted and never rang | nobody compared it with the clock | `a_reminder_that_cannot_ring_is_not_taken_silently` |
| A repeating task without a date was done after the first tick | there was no day to count from | `a_task_that_repeats_comes_back`, `a_task_that_repeats_waits_for_the_date` |
| A PIN of two digits at the first start seemed to be set | the page went on without a word | `a_pin_that_is_too_short_does_not_look_set` |
| Ten wrong codes erased everything private, and nobody said so | the vault was simply empty | `the_owner_is_told_what_ten_wrong_pins_have_erased`, `a_power_cut_anywhere_ends_with_all_erased_and_the_truth_told` |
| A short word was taken for the secret of a one-time code | almost every short word is valid Base32 | `a_word_is_not_the_secret_of_a_code`, `a_short_secret_that_is_there_goes_on` |
| The battery saver was on at 49 % | the switch came from a time when it did nothing | `invented_settings_are_forgotten` |
| A full or broken card was not told on the device, only in the simulator | the firmware never asked | `test_a_card_that_cannot_be_written_is_told` |

## Card, sync and files

| What happened | Cause | Guard |
|---|---|---|
| On a full card nothing could be deleted | the trash needs room for its note | `on_a_full_card_things_can_go_for_good`, `what_the_trash_has_no_room_for_goes_only_after_a_question` |
| A sync broke off on a slow disk, each time anew | the computer flushed for more than a minute without a word, and the device hung up | `a_slow_disk_ends_no_sync` in `handsync` and in hand-sim, `a_slow_disk_ends_no_get`, `a_disk_that_hangs_ends_it` |
| After a computer stopped in the middle of a file the port was deaf for a minute | the device went on waiting for the rest | `files_that_stop_coming`, `files_that_begin_anew` |
| After a long write that broke off a card stayed busy until it lost its power | likely commands that went to it while it was busy; not shown | `a_card_may_be_busy_a_little_later`, `a_lost_answer_does_not_leave_the_card_waiting`, `a_card_that_is_busy_for_ever_is_told_from_none` |

## Music, recorder and Rune

| What happened | Cause | Guard |
|---|---|---|
| The sample Tables did not start, and an app said eight times "Failed to allocate" | the language, the compiler and their holes filled Rune's memory; the PC has no end of it | `every_sample_has_room`, `pieces_never_meet_and_all_comes_back` |
| No app in Rune ran in a start without the sync, or without the player | a task asked again and again for something that never came (`OnceLock::get`), and Rune is below everybody else | `clippy.toml` of the firmware forbids that function |
| With the player in the firmware no PIN could be checked, and right ones would have counted as wrong | the 2 MB for comparing had been given to others | `without_memory_no_code_is_compared_counted_or_set`, `never_two_at_once`; `check_psram.py` in the gate |
| A program that was deleted could still be chosen among the last apps | nobody took it out | `the_switcher_forgets_a_program_that_is_deleted` |
| A changed app went on with its old data, and nothing offered to clear them | the menu of the output lacked it | `a_changed_start_runs_when_the_data_is_cleared` |

## Radios, power and the chip

| What happened | Cause | Guard |
|---|---|---|
| A device that was switched on and never touched did not lock itself | the time for it was worked out with keys and touches only | `a_device_that_nobody_touched_since_the_start_locks_itself` |
| Torn pictures: single bytes did not reach the panel | 40 MHz was too fast for it, and it cannot say so | `test_the_panel_gets_its_data_slowly_enough`. Only the glass shows the fault itself: look at it after each installation |
| The first long message by Reticulum ended the firmware | its check took more stack than the thread had, and `check_stack.py` did not know that it runs there | `check_stack.py` in the gate, for every firmware |
| Messages of the mesh had no date, and deleted ones never went | the firmware never told them the time | `what_was_heard_has_a_time_and_what_was_deleted_goes` |
| The processor did not sleep once Wi-Fi was lost | tasks that waited for a network woke each other | `those_who_wait_for_a_network_let_the_processor_sleep` |
| The device never slept, then its clock went wrong in sleep | a time limit that was too short, and an oscillator that runs faster as the chip cools | `a_comparison_that_fails_does_not_keep_the_device_awake`, `the_clock_stays_right_while_the_chip_cools` |
| The watchdog stood still in light sleep | the library lets it pause there | `test_the_watchdog_counts_in_sleep`. That it bites in sleep was not tried |
| LoRa gave up after three minutes of listening in turns | a mark that each waking leaves was taken for a fault | `a_check_in_turns_lets_the_cycle_go_on`, `turns_go_on_and_leave_nothing_behind` |
| The gauge had taken the size of the cell, and the start called it a failure | it tells the new size seconds later | `sets_the_capacity_once` |
| A Bluetooth keyboard was called forgotten, or never came back | a connection that ended early counted as a wrong key | `a_connection_that_ends_too_early_is_no_wrong_key`, `a_connection_that_does_not_come_about_is_begun_again` |

## Without a guard

- The display, the sound, the buses and the sleep of the real chip: no test on a PC sees them. What a change there needs is in [WORKING](WORKING.md#firmware).
- The whole of a release has been built, installed and taken back only as a trial. [What is not there yet](guide/not-yet.md) says what nobody has tried.
