// The notification service extension. Each remote alert that names an agent
// (`mutable-content`) passes through here before iOS shows it. The app's Rust
// library asks the paired computer who and what the alert is about
// (`src/alert_content.rs`). This file only moves the alert in and out, and
// shows it as delivered whenever that answer does not come in time.

#import <Foundation/Foundation.h>
#import <UserNotifications/UserNotifications.h>

// The arriving alert's whole JSON payload plus a JSON array of previously
// delivered remote alerts in; a JSON object with `title`, `body` and optional
// `subtitle`, `category`, `reply`, `thread`, `matter` and `withdraw` out, or
// NULL to keep the alert as it is.
extern char *dure_alert_content(
    const uint8_t *payload,
    size_t length,
    const uint8_t *delivered,
    size_t delivered_length
);
extern void dure_alert_text_free(char *text);

@interface NotificationService : UNNotificationServiceExtension
@end

@implementation NotificationService {
    void (^_contentHandler)(UNNotificationContent *);
    UNNotificationContent *_delivered;
}

- (void)didReceiveNotificationRequest:(UNNotificationRequest *)request
                   withContentHandler:(void (^)(UNNotificationContent *))contentHandler {
    UNNotificationContent *delivered = request.content;
    NSString *incomingId = request.identifier;
    @synchronized(self) {
        _contentHandler = [contentHandler copy];
        _delivered = delivered;
    }
    UNUserNotificationCenter *center = [UNUserNotificationCenter currentNotificationCenter];
    [center getNotificationSettingsWithCompletionHandler:^(UNNotificationSettings *settings) {
        BOOL previews = settings.showPreviewsSetting != UNShowPreviewsSettingNever;
        [center getDeliveredNotificationsWithCompletionHandler:^(NSArray<UNNotification *> *notifications) {
            NSMutableArray *shown = [NSMutableArray array];
            for (UNNotification *note in notifications) {
                UNNotificationRequest *existing = note.request;
                if (![existing.trigger isKindOfClass:[UNPushNotificationTrigger class]]) continue;
                NSString *identifier = existing.identifier;
                if (!identifier.length
                    || [identifier hasPrefix:@"dure.notice."]
                    || [identifier isEqualToString:incomingId]) {
                    continue;
                }
                NSDictionary *info = existing.content.userInfo;
                if (![NSJSONSerialization isValidJSONObject:info]) continue;
                [shown addObject:@{@"identifier": identifier, @"userInfo": info}];
            }
            NSData *existingJson = shown.count > 0
                ? [NSJSONSerialization dataWithJSONObject:shown options:0 error:nil]
                : nil;
            // The answer crosses the network: never on the thread iOS called us on.
            dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
                NSArray<NSString *> *withdraw = nil;
                UNNotificationContent *rewritten = [NotificationService rewritten:delivered
                                                                         previews:previews
                                                                        delivered:existingJson
                                                                         withdraw:&withdraw];
                UNNotificationContent *finalContent = rewritten ?: delivered;
                if (withdraw.count > 0) {
                    [center removeDeliveredNotificationsWithIdentifiers:withdraw];
                    // `removeDeliveredNotificationsWithIdentifiers:` runs asynchronously
                    // with no completion handler. Round-trip one barrier query (capped
                    // at 1 s) so the removal lands before iOS ends the extension.
                    dispatch_after(
                        dispatch_time(DISPATCH_TIME_NOW, (int64_t)(1 * NSEC_PER_SEC)),
                        dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0),
                        ^{ [self finish:finalContent]; }
                    );
                    [center getDeliveredNotificationsWithCompletionHandler:^(__unused NSArray<UNNotification *> *remaining) {
                        [self finish:finalContent];
                    }];
                    return;
                }
                [self finish:finalContent];
            });
        }];
    }];
}

// iOS gives up on the alert soon: it is shown as the relay sent it.
- (void)serviceExtensionTimeWillExpire {
    UNNotificationContent *delivered;
    @synchronized(self) {
        delivered = _delivered;
    }
    [self finish:delivered];
}

// Hands iOS the alert once, whichever of the answer and the deadline is first.
- (void)finish:(UNNotificationContent *)content {
    void (^handler)(UNNotificationContent *);
    @synchronized(self) {
        handler = _contentHandler;
        _contentHandler = nil;
    }
    if (handler) handler(content);
}

+ (UNNotificationContent *)rewritten:(UNNotificationContent *)delivered
                            previews:(BOOL)previews
                           delivered:(NSData *)existingJson
                            withdraw:(NSArray<NSString *> **)withdrawOut {
    NSDictionary *original = delivered.userInfo;
    if (![NSJSONSerialization isValidJSONObject:original]) return nil;
    NSData *payload = [NSJSONSerialization dataWithJSONObject:original options:0 error:nil];
    if (!payload) return nil;
    char *answer = dure_alert_content(
        payload.bytes,
        payload.length,
        existingJson ? existingJson.bytes : NULL,
        existingJson ? existingJson.length : 0
    );
    if (!answer) return nil;
    NSData *json = [NSData dataWithBytes:answer length:strlen(answer)];
    dure_alert_text_free(answer);
    NSDictionary *text = [NSJSONSerialization JSONObjectWithData:json options:0 error:nil];
    if (![text isKindOfClass:[NSDictionary class]]) return nil;
    NSArray *rawWithdraw = text[@"withdraw"];
    if (withdrawOut && [rawWithdraw isKindOfClass:[NSArray class]]) {
        NSMutableArray<NSString *> *ids = [NSMutableArray array];
        for (id item in rawWithdraw) {
            if ([item isKindOfClass:[NSString class]]
                && [(NSString *)item length] > 0
                && ![(NSString *)item hasPrefix:@"dure.notice."]) {
                [ids addObject:item];
            }
        }
        if (ids.count > 0) *withdrawOut = ids;
    }
    NSString *title = text[@"title"];
    NSString *subtitle = text[@"subtitle"];
    NSString *body = text[@"body"];
    NSString *category = text[@"category"];
    NSString *thread = text[@"thread"];
    if (![title isKindOfClass:[NSString class]] || ![body isKindOfClass:[NSString class]]) return nil;
    UNMutableNotificationContent *content = [delivered mutableCopy];
    content.title = title;
    content.body = body;
    if ([subtitle isKindOfClass:[NSString class]]) content.subtitle = subtitle;
    // Which actions the new text allows: Allow once only beside a whole request,
    // and none (an empty name) when the computer takes no answer to it.
    // While the phone shows no previews, the request can't be read on the
    // alert: a tap opens the app, where it can be answered.
    NSMutableDictionary *info = nil;
    if ([category isKindOfClass:[NSString class]]) {
        BOOL answersRequest = [category hasSuffix:@".request"] || [category hasSuffix:@".request.whole"];
        BOOL answersTurn = [text[@"reply"] isKindOfClass:[NSDictionary class]];
        content.categoryIdentifier = !previews && (answersRequest || answersTurn) ? @"" : category;
        // Only the rewritten alert holds the target. Expiry returns the
        // original, which has neither the words nor the Reply action.
        if (previews && answersTurn && [category isEqualToString:@"dure.reply"]) {
            info = [original mutableCopy];
            info[@"answerReply"] = text[@"reply"];
        }
    }
    if ([text[@"matter"] isKindOfClass:[NSDictionary class]]) {
        if (!info) info = [original mutableCopy];
        info[@"alertMatter"] = text[@"matter"];
    }
    if (info) content.userInfo = info;
    // The messages of one conversation stand in one stack.
    if ([thread isKindOfClass:[NSString class]]) content.threadIdentifier = thread;
    return content;
}

@end
