// Tests one temporary item on a disposable runner. The caller supplies
// the expected bytes on stdin. Only the status and equality are printed.
#import <Foundation/Foundation.h>
#import <LocalAuthentication/LocalAuthentication.h>
#import <Security/Security.h>

static OSStatus probe(NSString *group, NSString *action, NSString *account, NSData *value) {
  LAContext *context = [LAContext new];
  context.interactionNotAllowed = YES;
  NSMutableDictionary *query = [@{
    (id)kSecClass: (id)kSecClassGenericPassword,
    (id)kSecAttrService: @"io.hebbian.ade.keychain-access-probe",
    (id)kSecAttrAccount: account,
    (id)kSecAttrAccessGroup: group,
    (id)kSecUseDataProtectionKeychain: @YES,
    (id)kSecAttrSynchronizable: @NO,
    (id)kSecUseAuthenticationContext: context,
  } mutableCopy];
  if ([action isEqualToString:@"add"]) {
    query[(id)kSecAttrAccessible] = (id)kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly;
    query[(id)kSecValueData] = value;
    return SecItemAdd((__bridge CFDictionaryRef)query, NULL);
  }
  if ([action isEqualToString:@"delete"]) {
    return SecItemDelete((__bridge CFDictionaryRef)query);
  }
  query[(id)kSecReturnData] = @YES;
  CFTypeRef found = NULL;
  OSStatus status = SecItemCopyMatching((__bridge CFDictionaryRef)query, &found);
  id result = CFBridgingRelease(found);
  if (status == errSecSuccess) {
    puts([value isEqualToData:result] ? "same" : "different");
  }
  return status;
}

int main(int argc, char **argv) {
  @autoreleasepool {
    if (argc != 4) return 2;
    NSDictionary *env = NSProcessInfo.processInfo.environment;
    if (![env[@"GITHUB_ACTIONS"] isEqual:@"true"] ||
        ![env[@"RUNNER_ENVIRONMENT"] isEqual:@"github-hosted"]) return 2;
    NSString *account = @(argv[3]);
    if (![[NSUUID alloc] initWithUUIDString:account]) return 2;
    NSData *value = [NSFileHandle.fileHandleWithStandardInput readDataToEndOfFile];
    if (value.length != 32) return 2;
    printf("status=%d\n", (int)probe(@(argv[1]), @(argv[2]), account, value));
    return 0;
  }
}
