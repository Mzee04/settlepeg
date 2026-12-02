use anchor_lang::prelude::*;

#[error_code]
pub enum SettlePegError {
    #[msg("Market is not in the required phase for this action")]
    WrongPhase,
    #[msg("TAS quoting is closed: the fixing cutoff has passed")]
    QuotingClosed,
    #[msg("Basis ticks exceed the market's max basis")]
    BasisOutOfRange,
    #[msg("Quantity must be greater than zero")]
    ZeroQuantity,
    #[msg("Order size is below the minimum lot size")]
    OrderTooSmall,
    #[msg("Order size exceeds the maximum lot size")]
    OrderTooLarge,
    #[msg("Insufficient free margin")]
    InsufficientMargin,
    #[msg("Order book side is full")]
    BookFull,
    #[msg("Fill log is full")]
    FillLogFull,
    #[msg("Order would trade against your own resting order")]
    SelfTrade,
    #[msg("Order not found")]
    OrderNotFound,
    #[msg("Signer does not own this order")]
    NotOrderOwner,
    #[msg("Fixing window has not started yet")]
    FixingNotStarted,
    #[msg("Fixing window has already ended")]
    FixingWindowEnded,
    #[msg("Observation is outside the declared fixing window")]
    OutsideFixingWindow,
    #[msg("Only one observation per slot is allowed")]
    DuplicateObservationSlot,
    #[msg("Observations must be spaced by the declared minimum interval")]
    ObservationTooSoon,
    #[msg("Observation buffer is full")]
    ObservationBufferFull,
    #[msg("Fixing window has not ended yet")]
    FixingWindowOpen,
    #[msg("Not enough observations to publish an official print")]
    NotEnoughObservations,
    #[msg("Official print already published and is immutable: restatement rejected")]
    PrintAlreadyPublished,
    #[msg("Official print falls outside the market's settlement-price envelope")]
    PrintOutsideEnvelope,
    #[msg("A valid official print can be published; fixing cannot be aborted")]
    FixingPublishable,
    #[msg("Fill not found")]
    FillNotFound,
    #[msg("Fill already converted or voided")]
    FillAlreadySettled,
    #[msg("Fills must be converted in strict sequential order")]
    OutOfOrderConversion,
    #[msg("Margin account does not match the fill counterparty")]
    CounterpartyMismatch,
    #[msg("Converted entry price would be non-positive")]
    NonPositiveEntry,
    #[msg("Account is healthy and cannot be liquidated")]
    AccountHealthy,
    #[msg("No open position")]
    NoPosition,
    #[msg("Close size exceeds the open position")]
    CloseExceedsPosition,
    #[msg("Account would be insolvent after closing; it must be liquidated")]
    InsolventUseLiquidation,
    #[msg("House backstop exposure limit exceeded")]
    HouseExposureLimit,
    #[msg("Unauthorized signer")]
    Unauthorized,
    #[msg("Invalid price")]
    InvalidPrice,
    #[msg("Invalid market configuration")]
    InvalidConfig,
    #[msg("Fixing window must start in the future")]
    FixingWindowInPast,
    #[msg("Collateral mint must have exactly 6 decimals (USD-pegged SPL stablecoin)")]
    UnsupportedCollateralDecimals,
    #[msg("Arithmetic overflow")]
    MathOverflow,
    #[msg("Accounting invariant violated")]
    AccountingInvariantViolation,
    #[msg("Cannot liquidate yourself")]
    SelfLiquidation,
    #[msg("Post-print mark is stale")]
    StaleMark,
    #[msg("Uncovered bad debt outstanding: withdrawals paused until recapitalized")]
    BadDebtOutstanding,
    #[msg("Oracle mode does not allow this instruction")]
    WrongOracleMode,
    #[msg("Price account is not owned by the Pyth receiver program")]
    InvalidOracleOwner,
    #[msg("Price account data is malformed")]
    InvalidOracleAccount,
    #[msg("Pyth update is not fully verified")]
    OracleNotFullyVerified,
    #[msg("Pyth feed id does not match the market")]
    OracleFeedMismatch,
    #[msg("Pyth price is stale")]
    StaleOracle,
    #[msg("Pyth confidence interval too wide")]
    OracleConfidenceTooWide,
    #[msg("Pyth update is not newer than the previous observation")]
    OracleNotNewer,
    #[msg("Pyth publish time is in the future beyond the allowed clock drift")]
    OracleFromFuture,
    #[msg("This fixing-window bucket already has an observation")]
    ObservationBucketTaken,
    #[msg("A fresh post-print oracle mark (after the fixing window) is required")]
    PostPrintMarkRequired,
    #[msg("Insurance-backed house equity cannot cover margin plus stress loss on this exposure")]
    HouseUndercapitalized,
}
