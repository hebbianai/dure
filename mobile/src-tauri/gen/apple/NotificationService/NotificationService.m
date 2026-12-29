// The notification service extension. Each remote alert that names an agent
// (`mutable-content`) passes through here before iOS shows it. The app's Rust
// library asks the paired computer who and what the alert is about
// (`src/alert_content.rs`). This file only moves the alert in and out, and
// shows it as delivered whenever that answer does not come in time.

#import <Foundation/Foundation.h>
#import <UserNotifications/UserNotifications.h>

// The alert's whole JSON payload in; a JSON object with `title`, `body` and
// optional `subtitle`, `category`, `reply` and `thread` out, or NULL to keep the alert as
// it is.
extern char *dure_alert_text(const uint8_t *payload, size_t length);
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
    @synchronized(self) {
        _contentHandler = [contentHandler copy];
        _delivered = delivered;
    }
    [[UNUserNotificationCenter currentNotificationCenter]
        getNotificationSettingsWithCompletionHandler:^(UNNotificationSettings *settings) {
            BOOL previews = settings.showPreviewsSetting != UNShowPreviewsSettingNever;
            // The answer crosses the network: never on the thread iOS called us on.
            dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
                [self finish:[NotificationService rewritten:delivered previews:previews] ?: delivered];
            });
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

+ (UNNotificationContent *)rewritten:(UNNotificationContent *)delivered previews:(BOOL)previews {
    NSDictionary *original = delivered.userInfo;
    if (![NSJSONSerialization isValidJSONObject:original]) return nil;
    NSData *payload = [NSJSONSerialization dataWithJSONObject:original options:0 error:nil];
    if (!payload) return nil;
    char *answer = dure_alert_text(payload.bytes, payload.length);
    if (!answer) return nil;
    NSData *json = [NSData dataWithBytes:answer length:strlen(answer)];
    dure_alert_text_free(answer);
    NSDictionary *text = [NSJSONSerialization JSONObjectWithData:json options:0 error:nil];
    if (![text isKindOfClass:[NSDictionary class]]) return nil;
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
    if ([category isKindOfClass:[NSString class]]) {
        BOOL answersRequest = [category hasSuffix:@".request"] || [category hasSuffix:@".request.whole"];
        BOOL answersTurn = [text[@"reply"] isKindOfClass:[NSDictionary class]];
        content.categoryIdentifier = !previews && (answersRequest || answersTurn) ? @"" : category;
        // Only the rewritten alert holds the target. Expiry returns the
        // original, which has neither the words nor the Reply action.
        if (previews && answersTurn && [category isEqualToString:@"dure.reply"]) {
            NSMutableDictionary *info = [original mutableCopy];
            info[@"answerReply"] = text[@"reply"];
            content.userInfo = info;
        }
    }
    // The messages of one conversation stand in one stack.
    if ([thread isKindOfClass:[NSString class]]) content.threadIdentifier = thread;
    return content;
}

@end
