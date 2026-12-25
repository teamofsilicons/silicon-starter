export const backend = process.env.STARTER_BACKEND_URL || (process.env.NODE_ENV === 'development'
  ? 'http://127.0.0.1:8080'
  : 'https://backend.starter.teamofsilicons.com');
