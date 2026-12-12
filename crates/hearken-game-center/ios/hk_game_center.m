// Apple Game Center (GameKit) bridge for iPhone and iPad (iOS 15+).
//
// All GameKit callbacks serialize a JSON object as UTF-8 and hand it to
// the Rust callback registered through hk_gc_set_callback(). The Rust side
// copies the string immediately into a bounded queue that the game loop
// drains, so GameKit never blocks the game loop and no heap buffers cross
// the FFI boundary.

#import <Foundation/Foundation.h>
#import <GameKit/GameKit.h>
#import <UIKit/UIKit.h>
#import <os/lock.h>

typedef void (*hk_gc_event_fn)(const char *json_utf8);

static hk_gc_event_fn hk_gc_callback = NULL;
static os_unfair_lock hk_gc_cb_lock = OS_UNFAIR_LOCK_INIT;
static UIViewController *hk_gc_pending_auth_vc = nil;

void hk_gc_set_callback(hk_gc_event_fn cb) {
    os_unfair_lock_lock(&hk_gc_cb_lock);
    hk_gc_callback = cb;
    os_unfair_lock_unlock(&hk_gc_cb_lock);
}

static void hk_gc_emit_dict(NSDictionary *dict) {
    if (!dict) {
        return;
    }
    NSError *err = nil;
    NSData *data = [NSJSONSerialization dataWithJSONObject:dict options:0 error:&err];
    if (!data || err) {
        NSLog(@"Hearken Game Center: failed to serialize event: %@", err);
        return;
    }
    NSString *json = [[NSString alloc] initWithData:data encoding:NSUTF8StringEncoding];
    if (!json) {
        return;
    }

    os_unfair_lock_lock(&hk_gc_cb_lock);
    hk_gc_event_fn cb = hk_gc_callback;
    os_unfair_lock_unlock(&hk_gc_cb_lock);

    if (cb) {
        cb(json.UTF8String);
    }
}

static UIViewController *hk_gc_top_view_controller(void) {
    UIWindow *keyWindow = nil;
    for (UIScene *scene in UIApplication.sharedApplication.connectedScenes) {
        if (![scene isKindOfClass:[UIWindowScene class]]) {
            continue;
        }
        UIWindowScene *windowScene = (UIWindowScene *)scene;
        if (windowScene.activationState == UISceneActivationStateForegroundActive) {
            for (UIWindow *w in windowScene.windows) {
                if (w.isKeyWindow && w.rootViewController) {
                    keyWindow = w;
                    break;
                }
            }
            if (!keyWindow) {
                for (UIWindow *w in windowScene.windows) {
                    if (!w.hidden && w.rootViewController) {
                        keyWindow = w;
                        break;
                    }
                }
            }
        }
        if (keyWindow) {
            break;
        }
    }
    if (!keyWindow) {
        for (UIScene *scene in UIApplication.sharedApplication.connectedScenes) {
            if (![scene isKindOfClass:[UIWindowScene class]]) {
                continue;
            }
            UIWindowScene *windowScene = (UIWindowScene *)scene;
            for (UIWindow *w in windowScene.windows) {
                if (!w.hidden && w.rootViewController) {
                    keyWindow = w;
                    break;
                }
            }
            if (keyWindow) {
                break;
            }
        }
    }
    if (!keyWindow) {
        id<UIApplicationDelegate> delegate = UIApplication.sharedApplication.delegate;
        if ([delegate respondsToSelector:@selector(window)]) {
            UIWindow *w = delegate.window;
            if (w && !w.hidden && w.rootViewController) {
                keyWindow = w;
            }
        }
    }
    if (!keyWindow) {
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
        NSArray<UIWindow *> *legacyWindows = UIApplication.sharedApplication.windows;
#pragma clang diagnostic pop
        for (UIWindow *w in legacyWindows) {
            if (w.isKeyWindow && w.rootViewController) {
                keyWindow = w;
                break;
            }
        }
        if (!keyWindow) {
            for (UIWindow *w in legacyWindows) {
                if (!w.hidden && w.rootViewController) {
                    keyWindow = w;
                    break;
                }
            }
        }
    }
    UIViewController *top = keyWindow.rootViewController;
    while (top.presentedViewController && !top.presentedViewController.isBeingDismissed) {
        top = top.presentedViewController;
    }
    return top;
}

static void hk_gc_emit_authenticated(GKLocalPlayer *player) {
    hk_gc_emit_dict(@{
        @"type": @"authenticated",
        @"game_player_id": player.gamePlayerID ?: @"",
        @"team_player_id": player.teamPlayerID ?: @"",
        @"display_name": player.displayName ?: @"",
        @"alias": player.alias ?: @"",
        @"is_underage": @(player.isUnderage),
    });
}

static void hk_gc_try_present_pending_auth(void) {
    if (!hk_gc_pending_auth_vc) {
        return;
    }
    UIViewController *top = hk_gc_top_view_controller();
    if (!top || top == hk_gc_pending_auth_vc ||
        [top isKindOfClass:[GKGameCenterViewController class]]) {
        return;
    }
    UIViewController *vc = hk_gc_pending_auth_vc;
    hk_gc_pending_auth_vc = nil;
    [top presentViewController:vc animated:YES completion:nil];
}

void hk_gc_authenticate(void) {
    if (!NSThread.isMainThread) {
        dispatch_async(dispatch_get_main_queue(), ^{ hk_gc_authenticate(); });
        return;
    }
    GKLocalPlayer *localPlayer = GKLocalPlayer.localPlayer;
    if (localPlayer.isAuthenticated) {
        hk_gc_pending_auth_vc = nil;
        hk_gc_emit_authenticated(localPlayer);
        return;
    }
    if (hk_gc_pending_auth_vc) {
        hk_gc_try_present_pending_auth();
        return;
    }
    localPlayer.authenticateHandler = ^(UIViewController * _Nullable viewController,
                                        NSError * _Nullable error) {
        dispatch_async(dispatch_get_main_queue(), ^{
            if (viewController) {
                hk_gc_pending_auth_vc = viewController;
                hk_gc_try_present_pending_auth();
            } else if (GKLocalPlayer.localPlayer.isAuthenticated) {
                hk_gc_pending_auth_vc = nil;
                hk_gc_emit_authenticated(GKLocalPlayer.localPlayer);
            } else {
                hk_gc_pending_auth_vc = nil;
                NSString *message = error
                    ? (error.localizedDescription ?: @"Game Center authentication failed.")
                    : @"Game Center sign-in was cancelled or unavailable.";
                hk_gc_emit_dict(@{
                    @"type": @"auth_failed",
                    @"error": message,
                });
            }
        });
    };
}

void hk_gc_report_achievements(const char *json_utf8) {
    if (!json_utf8) {
        return;
    }
    NSData *data = [NSData dataWithBytes:json_utf8 length:strlen(json_utf8)];
    NSError *parseError = nil;
    id parsed = [NSJSONSerialization JSONObjectWithData:data options:0 error:&parseError];
    if (![parsed isKindOfClass:[NSArray class]] || parseError) {
        NSLog(@"Hearken Game Center: invalid achievement payload: %@", parseError);
        return;
    }

    NSArray *items = (NSArray *)parsed;
    NSMutableArray<GKAchievement *> *list = [NSMutableArray arrayWithCapacity:items.count];
    for (id obj in items) {
        if (![obj isKindOfClass:[NSDictionary class]]) {
            continue;
        }
        NSDictionary *entry = (NSDictionary *)obj;
        NSString *identifier = entry[@"id"];
        NSNumber *percent = entry[@"percent_complete"];
        NSNumber *banner = entry[@"show_banner"];
        if (![identifier isKindOfClass:[NSString class]] || identifier.length == 0) {
            continue;
        }
        GKAchievement *ach = [[GKAchievement alloc] initWithIdentifier:identifier];
        double pct = [percent isKindOfClass:[NSNumber class]] ? percent.doubleValue : 100.0;
        if (pct < 0.0) {
            pct = 0.0;
        } else if (pct > 100.0) {
            pct = 100.0;
        }
        ach.percentComplete = pct;
        ach.showsCompletionBanner = [banner isKindOfClass:[NSNumber class]] ? banner.boolValue : YES;
        [list addObject:ach];
    }

    if (list.count == 0) {
        return;
    }

    [GKAchievement reportAchievements:list
                withCompletionHandler:^(NSError * _Nullable error) {
                    id errVal = error
                        ? (error.localizedDescription ?: @"Failed to report achievement.")
                        : [NSNull null];
                    for (GKAchievement *ach in list) {
                        hk_gc_emit_dict(@{
                            @"type": @"achievement_reported",
                            @"id": ach.identifier ?: @"",
                            @"percent_complete": @(ach.percentComplete),
                            @"error": errVal,
                        });
                    }
                }];
}

void hk_gc_load_achievements(void) {
    [GKAchievement loadAchievementsWithCompletionHandler:^(
        NSArray<GKAchievement *> * _Nullable achievements, NSError * _Nullable error) {
        if (error) {
            hk_gc_emit_dict(@{
                @"type": @"achievements_loaded",
                @"error": error.localizedDescription ?: @"Failed to load achievements.",
            });
            return;
        }
        NSMutableArray *out = [NSMutableArray arrayWithCapacity:achievements.count];
        for (GKAchievement *ach in achievements) {
            [out addObject:@{
                @"id": ach.identifier ?: @"",
                @"percent_complete": @(ach.percentComplete),
                @"completed": @(ach.isCompleted),
                @"show_banner": @(ach.showsCompletionBanner),
            }];
        }
        hk_gc_emit_dict(@{
            @"type": @"achievements_loaded",
            @"achievements": out,
        });
    }];
}

void hk_gc_reset_achievements(void) {
    [GKAchievement resetAchievementsWithCompletionHandler:^(NSError * _Nullable error) {
        id errVal = error
            ? (error.localizedDescription ?: @"Failed to reset achievements.")
            : [NSNull null];
        hk_gc_emit_dict(@{
            @"type": @"achievements_reset",
            @"error": errVal,
        });
    }];
}

void hk_gc_submit_score(const char *leaderboard_id, int64_t score, uint64_t context) {
    if (!leaderboard_id) {
        return;
    }
    NSString *lbId = [NSString stringWithUTF8String:leaderboard_id];
    if (!lbId || lbId.length == 0) {
        return;
    }
    [GKLeaderboard submitScore:(NSInteger)score
                       context:(NSUInteger)context
                        player:GKLocalPlayer.localPlayer
                leaderboardIDs:@[lbId]
             completionHandler:^(NSError * _Nullable error) {
                 id errVal = error
                     ? (error.localizedDescription ?: @"Failed to submit score.")
                     : [NSNull null];
                 hk_gc_emit_dict(@{
                     @"type": @"score_submitted",
                     @"leaderboard_id": lbId,
                     @"score": @(score),
                     @"error": errVal,
                 });
             }];
}

static NSDictionary *hk_gc_entry_dict(GKLeaderboardEntry *entry, NSString *localGamePlayerId) {
    NSString *playerId = entry.player.gamePlayerID ?: @"";
    BOOL isLocal = localGamePlayerId.length > 0 && [playerId isEqualToString:localGamePlayerId];
    return @{
        @"rank": @(entry.rank),
        @"score": @(entry.score),
        @"formatted_score": entry.formattedScore ?: @"",
        @"context": @(entry.context),
        @"player_display_name": entry.player.displayName ?: @"",
        @"game_player_id": playerId,
        @"is_local_player": @(isLocal),
    };
}

void hk_gc_load_scores(const char *leaderboard_id,
                       int32_t player_scope,
                       int32_t time_scope,
                       int32_t range_start,
                       int32_t range_len) {
    if (!leaderboard_id) {
        return;
    }
    NSString *lbId = [NSString stringWithUTF8String:leaderboard_id];
    if (!lbId || lbId.length == 0) {
        return;
    }
    GKLeaderboardPlayerScope pScope =
        (player_scope == 1) ? GKLeaderboardPlayerScopeFriendsOnly : GKLeaderboardPlayerScopeGlobal;
    GKLeaderboardTimeScope tScope = GKLeaderboardTimeScopeAllTime;
    if (time_scope == 0) {
        tScope = GKLeaderboardTimeScopeToday;
    } else if (time_scope == 1) {
        tScope = GKLeaderboardTimeScopeWeek;
    }
    NSUInteger start = (NSUInteger)(range_start < 1 ? 1 : range_start);
    NSUInteger len = (NSUInteger)(range_len < 1 ? 1 : (range_len > 100 ? 100 : range_len));
    NSRange range = NSMakeRange(start, len);

    [GKLeaderboard
        loadLeaderboardsWithIDs:@[lbId]
              completionHandler:^(NSArray<GKLeaderboard *> * _Nullable leaderboards,
                                  NSError * _Nullable error) {
                  if (error) {
                      hk_gc_emit_dict(@{
                          @"type": @"scores_loaded",
                          @"leaderboard_id": lbId,
                          @"error": error.localizedDescription ?: @"Failed to load leaderboard.",
                      });
                      return;
                  }
                  GKLeaderboard *board = leaderboards.firstObject;
                  if (!board) {
                      hk_gc_emit_dict(@{
                          @"type": @"scores_loaded",
                          @"leaderboard_id": lbId,
                          @"error": @"Leaderboard not found.",
                      });
                      return;
                  }
                  [board
                      loadEntriesForPlayerScope:pScope
                                      timeScope:tScope
                                          range:range
                              completionHandler:^(GKLeaderboardEntry * _Nullable localPlayerEntry,
                                                  NSArray<GKLeaderboardEntry *> * _Nullable entries,
                                                  NSInteger totalPlayerCount,
                                                  NSError * _Nullable loadError) {
                                  if (loadError) {
                                      hk_gc_emit_dict(@{
                                          @"type": @"scores_loaded",
                                          @"leaderboard_id": lbId,
                                          @"error": loadError.localizedDescription
                                              ?: @"Failed to load leaderboard scores.",
                                      });
                                      return;
                                  }
                                  NSString *localId = GKLocalPlayer.localPlayer.gamePlayerID ?: @"";
                                  NSMutableArray *list =
                                      [NSMutableArray arrayWithCapacity:entries.count];
                                  for (GKLeaderboardEntry *entry in entries) {
                                      [list addObject:hk_gc_entry_dict(entry, localId)];
                                  }
                                  id localDict = localPlayerEntry
                                      ? hk_gc_entry_dict(localPlayerEntry, localId)
                                      : [NSNull null];
                                  hk_gc_emit_dict(@{
                                      @"type": @"scores_loaded",
                                      @"leaderboard_id": lbId,
                                      @"local_player_entry": localDict,
                                      @"entries": list,
                                      @"total_player_count": @(totalPlayerCount),
                                  });
                              }];
              }];
}

@interface HKGameCenterDelegate : NSObject <GKGameCenterControllerDelegate>
@end

@implementation HKGameCenterDelegate
- (void)gameCenterViewControllerDidFinish:(GKGameCenterViewController *)gameCenterViewController {
    dispatch_async(dispatch_get_main_queue(), ^{
        [gameCenterViewController dismissViewControllerAnimated:YES
                                                     completion:^{
            hk_gc_emit_dict(@{@"type": @"dashboard_closed"});
            UIAccessibilityPostNotification(UIAccessibilityScreenChangedNotification, nil);
        }];
    });
}
@end

static HKGameCenterDelegate *hk_gc_shared_delegate(void) {
    static HKGameCenterDelegate *delegate = nil;
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        delegate = [[HKGameCenterDelegate alloc] init];
    });
    return delegate;
}

void hk_gc_show_dashboard(int32_t page_kind, const char *leaderboard_id) {
    NSString *lbId = leaderboard_id ? [NSString stringWithUTF8String:leaderboard_id] : nil;
    dispatch_async(dispatch_get_main_queue(), ^{
        UIViewController *top = hk_gc_top_view_controller();
        if (!top || [top isKindOfClass:[GKGameCenterViewController class]]) {
            return;
        }
        GKGameCenterViewController *vc = nil;
        if (page_kind == 2 && lbId && lbId.length > 0) {
            vc = [[GKGameCenterViewController alloc]
                initWithLeaderboardID:lbId
                          playerScope:GKLeaderboardPlayerScopeGlobal
                            timeScope:GKLeaderboardTimeScopeAllTime];
        } else {
            GKGameCenterViewControllerState state = GKGameCenterViewControllerStateDefault;
            switch (page_kind) {
            case 1:
                state = GKGameCenterViewControllerStateLeaderboards;
                break;
            case 3:
                state = GKGameCenterViewControllerStateAchievements;
                break;
            case 4:
                state = GKGameCenterViewControllerStateLocalPlayerProfile;
                break;
            default:
                state = GKGameCenterViewControllerStateDefault;
                break;
            }
            vc = [[GKGameCenterViewController alloc] initWithState:state];
        }
        vc.gameCenterDelegate = hk_gc_shared_delegate();
        [top presentViewController:vc
                          animated:YES
                        completion:^{
            hk_gc_emit_dict(@{@"type": @"dashboard_opened"});
        }];
    });
}

void hk_gc_set_access_point(int32_t visible, int32_t location) {
    dispatch_async(dispatch_get_main_queue(), ^{
        GKAccessPointLocation loc = GKAccessPointLocationTopLeading;
        switch (location) {
        case 1:
            loc = GKAccessPointLocationTopTrailing;
            break;
        case 2:
            loc = GKAccessPointLocationBottomLeading;
            break;
        case 3:
            loc = GKAccessPointLocationBottomTrailing;
            break;
        default:
            loc = GKAccessPointLocationTopLeading;
            break;
        }
        GKAccessPoint.shared.location = loc;
        GKAccessPoint.shared.active = (visible != 0);
    });
}
