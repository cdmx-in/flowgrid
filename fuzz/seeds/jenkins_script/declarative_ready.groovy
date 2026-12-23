pipeline {
  agent { docker { image 'node:20-alpine' } }
  options { timeout(time: 30, unit: 'MINUTES') }
  stages {
    stage('Install') { steps { sh 'npm ci' } }
    stage('Test') {
      steps {
        sh '''
          npm test
          npm run lint
        '''
      }
    }
  }
}
