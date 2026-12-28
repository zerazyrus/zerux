#import <React/RCTUIManager.h>
#import <React/RCTViewManager.h>

@interface ZeruxSourceTextManager : RCTViewManager
@end

@implementation ZeruxSourceTextManager

RCT_EXPORT_MODULE(ZeruxSourceText)

- (UIView *)view {
  return [[UIView alloc] init];
}

@end

@interface ZeruxSourceTextRunManager : RCTViewManager
@end

@implementation ZeruxSourceTextRunManager

RCT_EXPORT_MODULE(ZeruxSourceTextRun)

- (UIView *)view {
  return nil;
}

@end
